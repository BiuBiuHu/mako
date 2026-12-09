use crate::{
    Agent, ApprovalDecision, Cancelled, EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent,
    RuntimeReply, RuntimeSnapshot, RuntimeStatus, approvals::Approvals,
};
use anyhow::{Context, Result, ensure};
use futures_util::FutureExt;
use han_agent_sdk::ModelProvider;
use std::sync::{Arc, Mutex};
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

struct State {
    snapshot: RuntimeSnapshot,
    active: Option<CancellationToken>,
    closed: bool,
}

struct Inner {
    approvals: Option<Approvals>,
    agent: tokio::sync::Mutex<Agent>,
    state: Mutex<State>,
    events: broadcast::Sender<EventEnvelope>,
    snapshots: watch::Sender<RuntimeSnapshot>,
}

impl Inner {
    fn emit(&self, state: &mut State, event: RuntimeEvent) {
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
            approvals_enabled: interactive,
            permissions: agent.permissions(),
            provider: agent.session.provider.clone(),
            model: agent.session.model.clone(),
            ..RuntimeSnapshot::default()
        };
        let (events, _) = broadcast::channel(256);
        let (snapshots, _) = watch::channel(initial.clone());
        Self {
            inner: Arc::new(Inner {
                approvals,
                agent: tokio::sync::Mutex::new(agent),
                state: Mutex::new(State {
                    snapshot: initial,
                    active: None,
                    closed: false,
                }),
                events,
                snapshots,
            }),
            lifetime: Arc::new(ClientLifetime(CancellationToken::new())),
        }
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
        agent.switch_model(provider, name, model)?;
        state.snapshot.provider = name.into();
        state.snapshot.model = model.into();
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
        let prompt = prompt.into();
        ensure!(!prompt.trim().is_empty(), "任务不能为空");
        let executor = tokio::runtime::Handle::try_current()?;
        let token = self.lifetime.0.child_token();
        let run_id;
        {
            let mut state = self.inner.state.lock().unwrap();
            ensure!(!state.closed, "Runtime 已关闭");
            ensure!(state.active.is_none(), "Runtime 正在执行其他任务");
            state.snapshot.run_id += 1;
            run_id = state.snapshot.run_id;
            if let Some(approvals) = &self.inner.approvals {
                approvals.start_run(run_id);
            }
            state.snapshot.status = RuntimeStatus::Running;
            state.snapshot.last_result = None;
            state.snapshot.last_error = None;
            state.active = Some(token.clone());
            self.inner.emit(
                &mut state,
                RuntimeEvent::Started {
                    prompt: prompt.clone(),
                },
            );
        }
        let inner = self.inner.clone();
        executor.spawn(async move {
            let mut agent = inner.agent.lock().await;
            let progress = |event| {
                let mut state = inner.state.lock().unwrap();
                inner.emit(&mut state, RuntimeEvent::Progress { event });
            };
            let outcome =
                std::panic::AssertUnwindSafe(agent.run_with_control(&prompt, &token, &progress))
                    .catch_unwind()
                    .await;
            let mut state = inner.state.lock().unwrap();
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
            match outcome {
                Ok(result) => {
                    state.snapshot.status = RuntimeStatus::Completed;
                    state.snapshot.last_result = Some(result.clone());
                    inner.emit(&mut state, RuntimeEvent::Completed { result });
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
    }

    pub async fn dispatch(&self, command: RuntimeCommand) -> Result<RuntimeReply> {
        Ok(match command {
            RuntimeCommand::Approve {
                run_id,
                approval_id,
                decision,
            } => RuntimeReply::ApprovalSubmitted {
                accepted: self.approve(run_id, approval_id, decision),
            },
            RuntimeCommand::Submit { prompt } => RuntimeReply::Started {
                run_id: self.submit(prompt)?,
            },
            RuntimeCommand::Cancel { run_id } => RuntimeReply::CancellationRequested {
                accepted: self.cancel(run_id),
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
