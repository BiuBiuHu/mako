use crate::{
    Agent, ApprovalDecision, Cancelled, EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent,
    RuntimeReply, RuntimeSnapshot, RuntimeStatus, approvals::Approvals,
};
use anyhow::{Context, Result, ensure};
use futures_util::FutureExt;
use mako_sdk::ModelProvider;
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

struct State {
    snapshot: RuntimeSnapshot,
    active: Option<CancellationToken>,
    /// The in-flight next-prompt suggestion request, if any. Cancelled whenever
    /// the conversation moves on (new run, session or model change, shutdown);
    /// a cancelled request never emits its result. See docs/prompt-suggestion.
    suggestion: Option<CancellationToken>,
    closed: bool,
}

impl State {
    fn cancel_suggestion(&mut self) {
        if let Some(token) = self.suggestion.take() {
            token.cancel();
        }
    }
}

struct Inner {
    approvals: Option<Approvals>,
    mcp: Option<Arc<mako_sdk::McpHub>>,
    hooks: Arc<mako_sdk::Hooks>,
    web_search: Option<mako_sdk::web::SearchStatus>,
    steering: crate::agent::Steering,
    goal_pause: Arc<std::sync::atomic::AtomicBool>,
    /// The current provider rejected the suggestion request that keeps the
    /// thinking-history setting; send the plain variant (docs/prompt-suggestion).
    suggest_plain: std::sync::atomic::AtomicBool,
    agent: tokio::sync::Mutex<Agent>,
    state: Mutex<State>,
    events: broadcast::Sender<EventEnvelope>,
    snapshots: watch::Sender<RuntimeSnapshot>,
}

impl Inner {
    fn emit(&self, state: &mut State, event: RuntimeEvent) {
        if let RuntimeEvent::Notice { message } = &event {
            state.snapshot.notice = Some(message.clone());
        }
        if let RuntimeEvent::Progress {
            event: ProgressEvent::ContextUsage { usage },
        } = &event
        {
            state.snapshot.context = Some(Arc::new(usage.clone()));
        }
        match &event {
            RuntimeEvent::Progress {
                event: ProgressEvent::TeamUpdated { team },
            } => state.snapshot.team = Some(Arc::new(team.clone())),
            RuntimeEvent::Progress {
                event: ProgressEvent::TeamModeChanged { enabled },
            } => {
                state.snapshot.team_mode = *enabled;
                if !enabled {
                    state.snapshot.team = None;
                }
            }
            RuntimeEvent::Progress {
                event: ProgressEvent::CodeModeChanged { enabled },
            } => state.snapshot.code_mode = *enabled,
            RuntimeEvent::Progress {
                event: ProgressEvent::GoalUpdated { goal },
            } => state.snapshot.goal = goal.clone().map(Arc::new),
            _ => {}
        }
        state.snapshot.phase = match &event {
            RuntimeEvent::Progress {
                event: ProgressEvent::StepStarted { .. },
            } => "等待模型".into(),
            RuntimeEvent::Progress {
                event: ProgressEvent::ToolStarted { name, .. },
            } => format!("执行 {name}"),
            RuntimeEvent::Progress {
                event: ProgressEvent::ApprovalRequested { .. },
            } => "等待审批".into(),
            RuntimeEvent::Completed { .. } => "完成".into(),
            RuntimeEvent::Cancelled => "已取消".into(),
            RuntimeEvent::Failed { .. } => "失败".into(),
            _ => state.snapshot.phase.clone(),
        };
        match &event {
            RuntimeEvent::Progress {
                event: ProgressEvent::ApprovalRequested { request },
            } => {
                state.snapshot.pending_approval = Some(request.clone());
            }
            RuntimeEvent::Progress {
                event: ProgressEvent::ApprovalResolved { .. },
            }
            | RuntimeEvent::Completed { .. }
            | RuntimeEvent::Cancelled
            | RuntimeEvent::Failed { .. }
            | RuntimeEvent::Closed => {
                state.snapshot.pending_approval = None;
            }
            _ => {}
        }
        if let Some(approvals) = &self.approvals {
            state.snapshot.permissions = approvals.permissions();
        }
        state.snapshot.sequence += 1;
        let envelope = EventEnvelope {
            sequence: state.snapshot.sequence,
            run_id: state.snapshot.run_id,
            event,
        };
        self.snapshots.send_replace(state.snapshot.clone());
        // No subscriber is a valid headless use case. A slow UI never blocks execution.
        let _ = self.events.send(envelope);
    }
}

struct ClientLifetime(CancellationToken);
impl Drop for ClientLifetime {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Cloneable frontend entry point. At most one run is active per handle family.
/// Dropping the last handle cancels its active run; shutdown waits for cleanup.
#[derive(Clone)]
pub struct RuntimeHandle {
    inner: Arc<Inner>,
    lifetime: Arc<ClientLifetime>,
}

impl RuntimeHandle {
    pub fn new(agent: Agent) -> Self {
        Self::build(agent, false)
    }

    /// Enables approval requests for write/shell tools. The host must answer them.
    pub fn new_interactive(agent: Agent) -> Self {
        Self::build(agent, true)
    }

    fn build(mut agent: Agent, interactive: bool) -> Self {
        let approvals = interactive.then(|| Approvals::new(agent.permissions()));
        if let Some(approvals) = &approvals {
            agent.enable_approvals(approvals.clone());
        }
        let initial = RuntimeSnapshot {
            workspace: agent.session.workspace.clone(),
            session_path: agent.session_path(),
            approvals_enabled: interactive,
            permissions: agent.permissions(),
            provider: agent.session.provider.clone(),
            model: agent.session.model.clone(),
            supports_images: agent.supports_images(),
            code_mode: agent.code_mode(),
            context: agent.context_usage().ok().map(Arc::new),
            team_mode: agent.team_mode(),
            team: agent.team_snapshot().map(Arc::new),
            goal: agent.session.goal.clone().map(Arc::new),
            ..RuntimeSnapshot::default()
        };
        let (events, _) = broadcast::channel(1024);
        let (snapshots, _) = watch::channel(initial.clone());
        let handle = Self {
            inner: Arc::new(Inner {
                approvals,
                mcp: agent.mcp(),
                hooks: agent.hooks(),
                web_search: agent.web_search_status(),
                steering: agent.steering_queue(),
                goal_pause: agent.goal_pause_flag(),
                suggest_plain: Default::default(),
                agent: tokio::sync::Mutex::new(agent),
                state: Mutex::new(State {
                    snapshot: initial,
                    active: None,
                    suggestion: None,
                    closed: false,
                }),
                events,
                snapshots,
            }),
            lifetime: Arc::new(ClientLifetime(CancellationToken::new())),
        };
        // Teammates run beside the lead's loop; their events join the same stream.
        let weak = Arc::downgrade(&handle.inner);
        handle
            .inner
            .agent
            .try_lock()
            .expect("new runtime agent is unlocked")
            .set_event_sink(Arc::new(move |event| {
                if let Some(inner) = weak.upgrade() {
                    let mut state = inner.state.lock().unwrap();
                    inner.emit(&mut state, RuntimeEvent::Progress { event });
                }
            }));
        handle
    }

    pub fn subscribe(&self) -> broadcast::Receiver<EventEnvelope> {
        self.inner.events.subscribe()
    }
    pub fn watch(&self) -> watch::Receiver<RuntimeSnapshot> {
        self.inner.snapshots.subscribe()
    }
    pub fn snapshot(&self) -> RuntimeSnapshot {
        self.inner.snapshots.borrow().clone()
    }

    pub fn transcript(&self) -> anyhow::Result<Vec<crate::TranscriptEntry>> {
        let agent = self
            .inner
            .agent
            .try_lock()
            .context("任务执行中，历史将在任务结束后可用")?;
        let mut entries = Vec::new();
        let names: std::collections::HashMap<_, _> = agent
            .session
            .messages
            .iter()
            .flat_map(|m| {
                m.tool_calls
                    .iter()
                    .map(|c| (c.id.as_str(), c.function.name.as_str()))
            })
            .collect();
        for message in &agent.session.messages {
            if let Some(content) = &message.content {
                if matches!(message.role.as_str(), "user" | "assistant") && !content.is_empty() {
                    let goal = message.role == "user"
                        && content.starts_with(crate::agent::GOAL_MESSAGE_MARK);
                    entries.push(crate::TranscriptEntry {
                        role: if goal {
                            "goal".into()
                        } else {
                            message.role.clone()
                        },
                        content: with_image_labels(content, &message.images),
                    });
                } else if message.role == "tool" {
                    let name = message
                        .tool_call_id
                        .as_deref()
                        .and_then(|id| names.get(id))
                        .copied()
                        .unwrap_or("tool");
                    entries.push(crate::TranscriptEntry {
                        role: format!("tool:{name}"),
                        content: content.clone(),
                    });
                }
            }
        }
        Ok(entries)
    }

    pub fn connection_info(&self, source: &str, endpoint: &str) {
        let mut state = self.inner.state.lock().unwrap();
        state.snapshot.credential_source = source.into();
        state.snapshot.endpoint = endpoint.into();
        self.inner.emit(
            &mut state,
            RuntimeEvent::Notice {
                message: format!("凭证来源：{source} · API：{endpoint}"),
            },
        );
    }
    pub fn notice(&self, message: impl Into<String>) {
        let mut state = self.inner.state.lock().unwrap();
        self.inner.emit(
            &mut state,
            RuntimeEvent::Notice {
                message: message.into(),
            },
        );
    }
    pub fn project(&self) -> Result<mako_sdk::ProjectContext> {
        Ok(self
            .inner
            .agent
            .try_lock()
            .context("请在当前任务结束后查看或重载项目配置")?
            .project
            .clone())
    }
    pub fn reload_project(&self) -> Result<()> {
        let mut agent = self
            .inner
            .agent
            .try_lock()
            .context("请先完成或取消当前任务")?;
        let mut state = self.inner.state.lock().unwrap();
        ensure!(
            !state.closed && state.active.is_none(),
            "请先完成或取消当前任务"
        );
        agent.reload_project()?;
        state.snapshot.context = agent.context_usage().ok().map(Arc::new);
        self.inner.emit(
            &mut state,
            RuntimeEvent::Notice {
                message: "项目 skills / rules / agents / 指令文件 / hooks 已重新加载".into(),
            },
        );
        Ok(())
    }
    pub fn new_session(&self) -> Result<()> {
        self.change_session(None)
    }

    pub fn resume_session(&self, path: &std::path::Path) -> Result<()> {
        let snapshot = self.snapshot();
        let path = crate::history::checked_path(&snapshot.workspace, path)?;
        self.change_session(Some(&path))
    }

    fn change_session(&self, resume: Option<&std::path::Path>) -> Result<()> {
        let mut agent = self
            .inner
            .agent
            .try_lock()
            .context("请先完成或取消当前任务")?;
        let mut state = self.inner.state.lock().unwrap();
        ensure!(
            !state.closed && state.active.is_none(),
            "请先完成或取消当前任务"
        );
        state.cancel_suggestion();
        if let Some(path) = resume {
            agent.set_session(path, true)?;
        } else {
            agent.new_conversation()?;
        }
        agent.reset_conversation_state();
        state.snapshot.team = agent.team_snapshot().map(Arc::new);
        state.snapshot.notice = None;
        state.snapshot.pending_approval = None;
        state.snapshot.session_path = agent.session_path();
        state.snapshot.context = agent.context_usage().ok().map(Arc::new);
        state.snapshot.goal = agent.session.goal.clone().map(Arc::new);
        state.snapshot.status = RuntimeStatus::Idle;
        state.snapshot.last_result = None;
        state.snapshot.last_error = None;
        state.snapshot.phase.clear();
        self.inner.emit(&mut state, RuntimeEvent::SessionReset);
        Ok(())
    }
    /// Only the interactive host can request an undo. No model tool exposes it.
    pub fn undo_file(&self, confirm: bool) -> Result<String> {
        let state = self.inner.state.lock().unwrap();
        ensure!(
            !state.closed && state.active.is_none(),
            "请先完成或取消当前任务"
        );
        let approvals = self
            .inner
            .approvals
            .as_ref()
            .context("当前宿主不支持撤销")?;
        approvals.undo(confirm)
    }
    pub fn revoke_permissions(&self) -> Result<()> {
        let mut state = self.inner.state.lock().unwrap();
        ensure!(
            !state.closed && state.active.is_none(),
            "请先完成或取消当前任务"
        );
        let approvals = self
            .inner
            .approvals
            .as_ref()
            .context("此宿主未启用交互审批，不能在本会话调整权限")?;
        approvals.revoke();
        self.inner.emit(
            &mut state,
            RuntimeEvent::Notice {
                message: "写入、Shell 和 MCP 会话权限已撤销，下次操作会重新询问".into(),
            },
        );
        Ok(())
    }
    pub async fn export_history(&self, path: &str) -> Result<()> {
        let history = self.transcript()?;
        let root = self.snapshot().workspace;
        ensure!(!root.join(path).exists(), "导出文件已存在，请更换文件名");
        let text = history
            .iter()
            .map(|e| format!("## {}\n\n{}", e.role, e.content))
            .collect::<Vec<_>>()
            .join("\n\n");
        let tools = mako_sdk::WorkspaceTools::new(
            &root,
            mako_sdk::Permissions {
                write: true,
                ..Default::default()
            },
        )?;
        let result = tools
            .execute(
                "write_file",
                &serde_json::json!({"path":path,"content":text}).to_string(),
            )
            .await;
        ensure!(result["ok"] == true, "导出失败：{}", result["error"]);
        Ok(())
    }

    pub fn switch_model(
        &self,
        provider: Box<dyn ModelProvider>,
        name: &str,
        model: &str,
    ) -> Result<()> {
        let mut agent = self
            .inner
            .agent
            .try_lock()
            .context("任务执行中，请先完成或取消任务再切换模型")?;
        let mut state = self.inner.state.lock().unwrap();
        ensure!(!state.closed, "Runtime 已关闭");
        ensure!(
            state.active.is_none(),
            "任务执行中，请先完成或取消任务再切换模型"
        );
        state.cancel_suggestion();
        self.inner
            .suggest_plain
            .store(false, std::sync::atomic::Ordering::Relaxed);
        agent.switch_model(provider, name, model)?;
        state.snapshot.context = agent.context_usage().ok().map(Arc::new);
        state.snapshot.provider = name.into();
        state.snapshot.model = model.into();
        state.snapshot.supports_images = agent.supports_images();
        state.snapshot.status = RuntimeStatus::Idle;
        state.snapshot.last_result = None;
        state.snapshot.last_error = None;
        self.inner.emit(
            &mut state,
            RuntimeEvent::ModelChanged {
                provider: name.into(),
                model: model.into(),
            },
        );
        Ok(())
    }

    pub fn submit(&self, prompt: impl Into<String>) -> Result<u64> {
        self.submit_with_images(prompt, Vec::new())
    }

    /// Submit a message with image attachments (see docs/image-input). Fails
    /// before starting when the current model does not accept images.
    pub fn submit_with_images(
        &self,
        prompt: impl Into<String>,
        images: Vec<mako_sdk::ImageRef>,
    ) -> Result<u64> {
        let prompt = prompt.into();
        ensure!(!prompt.trim().is_empty(), "任务不能为空");
        let shown = with_image_labels(&prompt, &images);
        if !images.is_empty() {
            let mut agent = self
                .inner
                .agent
                .try_lock()
                .context("Runtime 正在执行其他任务")?;
            agent.attach_images(images)?;
        }
        self.start(Job::Prompt(prompt), shown).inspect_err(|_| {
            // Never let a refused submit's images ride along with a later message.
            if let Ok(mut agent) = self.inner.agent.try_lock() {
                let _ = agent.attach_images(Vec::new());
            }
        })
    }

    /// Continue the previous task from the current conversation state without a
    /// new user message: after a pause at the step limit, a failure or a cancel.
    ///
    /// A paused goal (after an error, a cancel or /goal pause) is resumed as a
    /// goal, so `/retry` and Enter keep counting goal turns and budgets instead
    /// of running one plain step outside the goal.
    pub fn continue_run(&self) -> Result<u64> {
        let paused_goal = self
            .snapshot()
            .goal
            .is_some_and(|goal| goal.status == crate::GoalStatus::Paused);
        if paused_goal {
            return self.resume_goal(&crate::agent::GoalLimits::default());
        }
        self.start(Job::Continue, "继续上一任务".into())
    }

    /// The current goal (see docs/goal-mode).
    pub fn goal(&self) -> Option<crate::Goal> {
        self.snapshot().goal.map(|goal| (*goal).clone())
    }

    /// Set a new goal (replacing any other) and start working on it at once.
    pub fn set_goal(&self, objective: &str, limits: &crate::agent::GoalLimits) -> Result<u64> {
        let mut agent = self.idle_agent()?;
        agent.set_goal(objective, limits)?;
        let shown = format!("/goal {}", objective.trim());
        self.start_goal(agent, true, shown)
    }

    /// Resume a paused, blocked or budget-limited goal.
    pub fn resume_goal(&self, limits: &crate::agent::GoalLimits) -> Result<u64> {
        let mut agent = self.idle_agent()?;
        agent.prepare_resume(limits)?;
        self.start_goal(agent, false, "/goal resume".into())
    }

    fn start_goal(
        &self,
        agent: tokio::sync::MutexGuard<'_, Agent>,
        fresh: bool,
        shown: String,
    ) -> Result<u64> {
        let goal = agent.session.goal.clone();
        {
            let mut state = self.inner.state.lock().unwrap();
            self.inner.emit(
                &mut state,
                RuntimeEvent::Progress {
                    event: ProgressEvent::GoalUpdated { goal },
                },
            );
        }
        // The run task takes the agent lock; release it before starting.
        drop(agent);
        self.start(Job::Goal { fresh }, shown).inspect_err(|error| {
            if let Ok(mut agent) = self.inner.agent.try_lock() {
                agent.abort_goal_start(error);
                let goal = agent.session.goal.clone();
                let mut state = self.inner.state.lock().unwrap();
                self.inner.emit(
                    &mut state,
                    RuntimeEvent::Progress {
                        event: ProgressEvent::GoalUpdated { goal },
                    },
                );
            }
        })
    }

    /// Pause the running goal after its current turn. Esc (cancel) stops it at once.
    pub fn pause_goal(&self) -> Result<String> {
        let mut state = self.inner.state.lock().unwrap();
        let running = state.active.is_some();
        let active = state
            .snapshot
            .goal
            .as_ref()
            .is_some_and(|g| g.status == crate::GoalStatus::Active);
        ensure!(running && active, "目标没有在运行；/goal 查看状态");
        self.inner
            .goal_pause
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let message = "目标将在当前这一轮结束后暂停；要立即停止请按 Esc".to_owned();
        self.inner.emit(
            &mut state,
            RuntimeEvent::Notice {
                message: message.clone(),
            },
        );
        Ok(message)
    }

    /// Remove the goal. Only when idle: stop a running goal first.
    pub fn clear_goal(&self) -> Result<Option<crate::Goal>> {
        let mut agent = self
            .inner
            .agent
            .try_lock()
            .context("目标运行中，请先按 Esc 中断或 /goal pause 后再清除")?;
        let mut state = self.inner.state.lock().unwrap();
        ensure!(
            !state.closed && state.active.is_none(),
            "目标运行中，请先按 Esc 中断或 /goal pause 后再清除"
        );
        let goal = agent.clear_goal()?;
        self.inner.emit(
            &mut state,
            RuntimeEvent::Progress {
                event: ProgressEvent::GoalUpdated { goal: None },
            },
        );
        Ok(goal)
    }

    fn idle_agent(&self) -> Result<tokio::sync::MutexGuard<'_, Agent>> {
        let agent = self
            .inner
            .agent
            .try_lock()
            .context("任务执行中，请先完成或取消当前任务")?;
        let state = self.inner.state.lock().unwrap();
        ensure!(!state.closed, "Runtime 已关闭");
        ensure!(state.active.is_none(), "任务执行中，请先完成或取消当前任务");
        Ok(agent)
    }

    fn start(&self, job: Job, shown: String) -> Result<u64> {
        let executor = tokio::runtime::Handle::try_current()?;
        let token = self.lifetime.0.child_token();
        let run_id;
        {
            let mut state = self.inner.state.lock().unwrap();
            ensure!(!state.closed, "Runtime 已关闭");
            ensure!(state.active.is_none(), "Runtime 正在执行其他任务");
            state.cancel_suggestion();
            state.snapshot.run_id += 1;
            run_id = state.snapshot.run_id;
            if let Some(approvals) = &self.inner.approvals {
                approvals.start_run(run_id);
            }
            state.snapshot.status = RuntimeStatus::Running;
            state.snapshot.last_result = None;
            state.snapshot.last_error = None;
            state.active = Some(token.clone());
            // Messages for an earlier run must never leak into this one.
            self.inner.steering.lock().unwrap().clear();
            self.inner
                .emit(&mut state, RuntimeEvent::Started { prompt: shown });
        }
        let inner = self.inner.clone();
        let lifetime = self.lifetime.0.clone();
        executor.spawn(async move {
            let mut agent = inner.agent.lock().await;
            let progress = |event| {
                let mut state = inner.state.lock().unwrap();
                inner.emit(&mut state, RuntimeEvent::Progress { event });
            };
            let goal_run = matches!(job, Job::Goal { .. });
            let outcome = match &job {
                Job::Prompt(prompt) => {
                    std::panic::AssertUnwindSafe(agent.run_with_control(prompt, &token, &progress))
                        .catch_unwind()
                        .await
                }
                Job::Continue => {
                    std::panic::AssertUnwindSafe(agent.continue_with_control(&token, &progress))
                        .catch_unwind()
                        .await
                }
                Job::Goal { fresh } => {
                    std::panic::AssertUnwindSafe(agent.run_goal(*fresh, &token, &progress))
                        .catch_unwind()
                        .await
                }
            };
            let mut state = inner.state.lock().unwrap();
            // Covers /compact, /new-like resets and runs that ended before any model reply.
            if let Ok(usage) = agent.context_usage() {
                state.snapshot.context = Some(Arc::new(usage));
            }
            let outcome = match outcome {
                Ok(outcome) => outcome,
                Err(_) => {
                    state.closed = true;
                    Err(anyhow::anyhow!(
                        "执行器发生 panic；Runtime 已关闭，请检查文件状态后重建 Runtime"
                    ))
                }
            };
            state.active = None;
            // Anything still queued missed the run (cancel, failure or a late race).
            let texts: Vec<String> = inner.steering.lock().unwrap().drain(..).collect();
            if !texts.is_empty() {
                inner.emit(
                    &mut state,
                    RuntimeEvent::Progress {
                        event: ProgressEvent::SteeringDropped { texts },
                    },
                );
            }
            match outcome {
                Ok(result) => {
                    // Goal runs continue on their own and paused runs continue with
                    // Enter, so neither gets a suggestion; nor do runs without a model
                    // turn (/compact).
                    let suggest = state.snapshot.prompt_suggestions
                        && !goal_run
                        && !result.paused
                        && result.steps > 0;
                    state.snapshot.status = RuntimeStatus::Completed;
                    state.snapshot.last_result = Some(result.clone());
                    inner.emit(&mut state, RuntimeEvent::Completed { result });
                    if let Some(request) = suggest.then(|| agent.suggestion_request()).flatten() {
                        let token = lifetime.child_token();
                        state.suggestion = Some(token.clone());
                        tokio::spawn(suggest_next(inner.clone(), request, token));
                    }
                }
                Err(error) if error.downcast_ref::<Cancelled>().is_some() => {
                    state.snapshot.status = RuntimeStatus::Cancelled;
                    inner.emit(&mut state, RuntimeEvent::Cancelled);
                }
                Err(error) => {
                    let error = format!("{error:#}");
                    state.snapshot.status = RuntimeStatus::Failed;
                    state.snapshot.last_error = Some(error.clone());
                    inner.emit(&mut state, RuntimeEvent::Failed { error });
                }
            }
            if state.closed {
                state.snapshot.status = RuntimeStatus::Closed;
                inner.emit(&mut state, RuntimeEvent::Closed);
            }
        });
        Ok(run_id)
    }

    /// Turn next-prompt suggestions on or off for this runtime (`/suggest`).
    /// Turning them off also drops a request in flight.
    pub fn set_prompt_suggestions(&self, enabled: bool) {
        let mut state = self.inner.state.lock().unwrap();
        if !enabled {
            state.cancel_suggestion();
        }
        state.snapshot.prompt_suggestions = enabled;
        self.inner.snapshots.send_replace(state.snapshot.clone());
    }

    /// Drop the suggestion request in flight, if any: the user started typing,
    /// so its answer would no longer be shown.
    pub fn dismiss_suggestion(&self) {
        self.inner.state.lock().unwrap().cancel_suggestion();
    }

    /// Current context usage: computed when idle, otherwise the latest value from the run.
    pub fn context_usage(&self) -> Result<crate::ContextUsage> {
        if let Ok(agent) = self.inner.agent.try_lock() {
            let usage = agent.context_usage()?;
            let mut state = self.inner.state.lock().unwrap();
            state.snapshot.context = Some(Arc::new(usage.clone()));
            self.inner.snapshots.send_replace(state.snapshot.clone());
            return Ok(usage);
        }
        self.snapshot()
            .context
            .map(|usage| (*usage).clone())
            .context("任务执行中，尚无上下文统计；请在模型返回后重试")
    }

    /// Queue a message for the active run; it is delivered at the next step boundary.
    pub fn steer(&self, run_id: u64, prompt: impl Into<String>) -> Result<()> {
        let prompt = prompt.into();
        ensure!(!prompt.trim().is_empty(), "插话内容不能为空");
        ensure!(
            prompt.len() <= crate::agent::MAX_STEER_BYTES,
            "插话超过 16 KiB，请精简后重试"
        );
        let mut state = self.inner.state.lock().unwrap();
        ensure!(
            !state.closed && state.active.is_some() && state.snapshot.run_id == run_id,
            "没有正在执行的对应任务，无法插话"
        );
        {
            let mut queue = self.inner.steering.lock().unwrap();
            ensure!(
                queue.len() < crate::agent::MAX_QUEUED,
                "待送达的插话已达 {} 条上限",
                crate::agent::MAX_QUEUED
            );
            queue.push_back(prompt.clone());
        }
        self.inner.emit(
            &mut state,
            RuntimeEvent::Progress {
                event: ProgressEvent::SteeringQueued { text: prompt },
            },
        );
        Ok(())
    }

    /// Run IDs prevent a stale frontend cancel command from stopping a newer run.
    pub fn cancel(&self, run_id: u64) -> bool {
        let state = self.inner.state.lock().unwrap();
        if state.snapshot.run_id == run_id {
            if let Some(token) = &state.active {
                token.cancel();
                return true;
            }
        }
        false
    }

    /// Both IDs are required: a delayed UI response cannot authorize another call.
    pub fn approve(&self, run_id: u64, approval_id: u64, decision: ApprovalDecision) -> bool {
        let state = self.inner.state.lock().unwrap();
        if state.closed
            || state.snapshot.run_id != run_id
            || state
                .active
                .as_ref()
                .is_none_or(|token| token.is_cancelled())
        {
            return false;
        }
        self.inner
            .approvals
            .as_ref()
            .is_some_and(|a| a.respond(run_id, approval_id, decision))
    }

    pub async fn shutdown(&self) {
        let mut updates = self.watch();
        {
            let mut state = self.inner.state.lock().unwrap();
            state.closed = true;
            state.cancel_suggestion();
            if let Some(token) = &state.active {
                token.cancel();
            } else if state.snapshot.status != RuntimeStatus::Closed {
                state.snapshot.status = RuntimeStatus::Closed;
                self.inner.emit(&mut state, RuntimeEvent::Closed);
            }
        }
        while updates.borrow_and_update().status != RuntimeStatus::Closed {
            if updates.changed().await.is_err() {
                break;
            }
        }
        if let Some(mcp) = &self.inner.mcp {
            mcp.shutdown().await;
        }
    }

    /// MCP server connections, when the tool executor has any.
    pub fn mcp(&self) -> Option<Arc<mako_sdk::McpHub>> {
        self.inner.mcp.clone()
    }
    /// Lifecycle hooks, for `/hooks` and trust; see docs/hooks.
    pub fn hooks(&self) -> Arc<mako_sdk::Hooks> {
        self.inner.hooks.clone()
    }

    /// Which search API web_search uses, when the executor includes web tools.
    pub fn web_search_status(&self) -> Option<mako_sdk::web::SearchStatus> {
        self.inner.web_search.clone()
    }

    pub async fn dispatch(&self, command: RuntimeCommand) -> Result<RuntimeReply> {
        Ok(match command {
            RuntimeCommand::History => RuntimeReply::History {
                messages: self.transcript()?,
            },
            RuntimeCommand::Project => RuntimeReply::Project {
                context: self.project()?,
            },
            RuntimeCommand::ReloadProject => {
                self.reload_project()?;
                RuntimeReply::Updated
            }
            RuntimeCommand::NewSession => {
                self.new_session()?;
                RuntimeReply::Updated
            }
            RuntimeCommand::RevokePermissions => {
                self.revoke_permissions()?;
                RuntimeReply::Updated
            }
            RuntimeCommand::Approve {
                run_id,
                approval_id,
                decision,
            } => RuntimeReply::ApprovalSubmitted {
                accepted: self.approve(run_id, approval_id, decision),
            },
            RuntimeCommand::Submit { prompt, images } => {
                let root = self.snapshot().workspace;
                let images = images
                    .iter()
                    .map(|path| mako_sdk::ImageRef::from_file(&root.join(path)))
                    .collect::<Result<Vec<_>>>()?;
                RuntimeReply::Started {
                    run_id: self.submit_with_images(prompt, images)?,
                }
            }
            RuntimeCommand::Continue => RuntimeReply::Started {
                run_id: self.continue_run()?,
            },
            RuntimeCommand::Steer { run_id, prompt } => {
                self.steer(run_id, prompt)?;
                RuntimeReply::SteeringQueued
            }
            RuntimeCommand::Cancel { run_id } => RuntimeReply::CancellationRequested {
                accepted: self.cancel(run_id),
            },
            RuntimeCommand::Context => RuntimeReply::Context {
                usage: self.context_usage()?,
            },
            RuntimeCommand::Goal { action } => match action {
                crate::agent::GoalAction::Set { objective, limits } => RuntimeReply::Started {
                    run_id: self.set_goal(&objective, &limits)?,
                },
                crate::agent::GoalAction::Resume { limits } => RuntimeReply::Started {
                    run_id: self.resume_goal(&limits)?,
                },
                crate::agent::GoalAction::Pause => {
                    self.pause_goal()?;
                    RuntimeReply::Updated
                }
                crate::agent::GoalAction::Clear => {
                    self.clear_goal()?;
                    RuntimeReply::Updated
                }
                crate::agent::GoalAction::Status => RuntimeReply::Goal { goal: self.goal() },
            },
            RuntimeCommand::Snapshot => RuntimeReply::Snapshot {
                snapshot: self.snapshot(),
            },
            RuntimeCommand::Shutdown => {
                self.shutdown().await;
                RuntimeReply::Stopped
            }
        })
    }
}

/// Run one suggestion request and emit its result, unless the conversation
/// moved on meanwhile (the token is cancelled under the state lock, so the
/// check and the emit cannot race with a new run).
async fn suggest_next(
    inner: Arc<Inner>,
    request: crate::agent::SuggestionRequest,
    token: CancellationToken,
) {
    let outcome = request.run(&token, &inner.suggest_plain).await;
    let mut state = inner.state.lock().unwrap();
    if token.is_cancelled() || state.active.is_some() || state.closed {
        return;
    }
    state.suggestion = None;
    // Failures stay silent: a suggestion is optional and the user did not ask for it.
    if let Ok(Some(suggestion)) = outcome {
        inner.emit(
            &mut state,
            RuntimeEvent::PromptSuggestion {
                text: suggestion.text,
                usage: suggestion.usage,
            },
        );
    }
}

enum Job {
    Prompt(String),
    Continue,
    Goal { fresh: bool },
}

/// History text for a message with attachments: one `[图片] name size` line each.
pub(crate) fn with_image_labels(content: &str, images: &[mako_sdk::ImageRef]) -> String {
    let mut text = content.to_owned();
    for image in images {
        text.push_str(&format!("\n[图片] {}", image.label()));
    }
    text
}
