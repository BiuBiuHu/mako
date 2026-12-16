//! Terminal frontend. All execution is delegated to mako-runtime.
mod approvals;
mod commands;
mod conversation;
mod credentials;
mod editor;
mod keyboard;
mod models;
mod sessions;
mod tool_output;
use anyhow::{Result, ensure};
use conversation::{Entry, ToolEntry};
pub use credentials::{CredentialRecovery, credential_recovery, prompt_api_key_persisted};
use crossterm::{
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind,
    },
    execute,
};
use mako_runtime::{
    ApprovalDecision, EventEnvelope, ProgressEvent, RuntimeEvent, RuntimeHandle, RuntimeSnapshot,
    RuntimeStatus,
};
pub use models::{ModelPreset, select_model};
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style},
    text::{Line, Text},
    widgets::{Block, Borders, Paragraph},
};
use std::{
    collections::VecDeque,
    future::Future,
    io::{self, IsTerminal},
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Default)]
struct View {
    approval: approvals::ApprovalView,
    last_sequence: u64,
    editor: editor::Editor,
    started: Option<std::time::Instant>,
    show_tools: bool,
    popup: Option<String>,
    popup_scroll: usize,
    confirming_undo: bool,
    details: VecDeque<String>,
    search: Option<String>,
    light: bool,
    last_prompt: Option<String>,
    partial: String,
    /// Reasoning of the current model step, shown live and folded when it ends.
    /// Only the last `THINKING_KEEP_CHARS` are kept; see docs/stream-resilience.
    thinking: String,
    /// Characters in `thinking` (kept incrementally: counting is O(n)).
    thinking_chars: usize,
    /// Characters of this step's reasoning dropped from the front of `thinking`.
    thinking_dropped: usize,
    /// When the last model data (or any progress) arrived in the current run;
    /// the activity line says so when the model has been silent for a while.
    last_data: Option<std::time::Instant>,
    messages: VecDeque<Entry>,
    /// Ctrl+O: show tool output under each tool call; folded by default.
    expand_tools: bool,
    /// F6: mouse capture released so the terminal can select and copy text.
    select_mode: bool,
    /// Text of the last final answer, for `/copy`.
    last_answer: Option<String>,
    tools: VecDeque<String>,
    scroll: usize,
    scroll_max: usize,
    tool_scroll: usize,
    tool_scroll_max: usize,
    tool_column: u16,
    tools_focused: bool,
    rendered: Option<(u16, Vec<Line<'static>>)>,
    anchor: Option<(u16, usize)>,
    plan_mode: bool,
    plan_pending: bool,
    /// Team task list as last shown; a changed list is shown again.
    team_tasks: Vec<mako_runtime::TeamTask>,
    /// Goal status to show once the current goal run has printed its answer.
    goal_note: Option<String>,
    /// The goal was present at the last goal event (to report clearing).
    has_goal: bool,
    /// The last run stopped at the step limit; Enter on an empty input continues it.
    paused: bool,
    /// Ctrl+Q pressed once during a run; a second press within 2 s quits.
    quit_armed: Option<std::time::Instant>,
    /// `editor.edits` when the last run completed. A next-prompt suggestion is
    /// shown only if the user has not touched the input since (docs/prompt-suggestion).
    suggestion_edits: Option<u64>,
}

/// `缓存 85%`: prompt-cache hit rate of the last request, when the provider
/// reported one. See docs/cache-hit-rate.
fn cache_label(cache: &mako_runtime::CacheStats) -> Option<String> {
    cache
        .last
        .map(|last| format!("缓存 {}%", last.hit_percent()))
}

/// Tool-panel line for one suggestion request, so its cost is visible.
fn suggestion_cost(usage: &serde_json::Value) -> String {
    let output = usage["completion_tokens"]
        .as_u64()
        .or_else(|| usage["output_tokens"].as_u64())
        .unwrap_or(0);
    match mako_sdk::PromptCache::from_usage(usage) {
        Some(cache) => format!(
            "下一句建议：输入 {} tokens（缓存命中 {}%），输出 {output} tokens",
            cache.prompt_tokens,
            cache.hit_percent()
        ),
        None => format!(
            "下一句建议：输入 {} tokens，输出 {output} tokens",
            usage["prompt_tokens"].as_u64().unwrap_or(0)
        ),
    }
}

/// `上下文 23% · 29k/128k`, yellow when nearing compaction, red at the threshold.
fn context_label(usage: &mako_runtime::ContextUsage) -> (String, Color) {
    let k = |tokens: usize| {
        if tokens >= 1000 {
            format!("{}k", (tokens + 500) / 1000)
        } else {
            tokens.to_string()
        }
    };
    let color = if usage.estimated_tokens >= usage.compact_at {
        Color::Red
    } else if usage.percent() >= 60 {
        Color::Yellow
    } else {
        Color::Cyan
    };
    (
        format!(
            "上下文 {}% · {}/{}",
            usage.percent(),
            k(usage.estimated_tokens),
            k(usage.max_tokens)
        ),
        color,
    )
}

/// ` · 团队 3 人 · 2 工作中` while team mode is on.
fn team_label(snapshot: &RuntimeSnapshot) -> String {
    if !snapshot.team_mode {
        return String::new();
    }
    match &snapshot.team {
        Some(team) if !team.members.is_empty() => {
            let working = team.working();
            if working > 0 {
                format!(" · 团队 {} 人 · {working} 工作中", team.members.len())
            } else {
                format!(" · 团队 {} 人", team.members.len())
            }
        }
        _ => " · 团队模式".into(),
    }
}

fn todo_text(todos: &[mako_runtime::Todo]) -> String {
    if todos.is_empty() {
        return "待办清单已清空".into();
    }
    let done = todos
        .iter()
        .filter(|t| t.status == mako_runtime::TodoStatus::Completed)
        .count();
    let mut text = format!("待办 {done}/{}", todos.len());
    for todo in todos {
        let mark = match todo.status {
            mako_runtime::TodoStatus::Pending => "☐",
            mako_runtime::TodoStatus::InProgress => "▶",
            mako_runtime::TodoStatus::Completed => "☑",
        };
        text.push_str(&format!("\n{mark} {}", todo.content));
    }
    text
}

/// Seconds without model data after which the activity line says so: a
/// running clock alone cannot tell "still receiving" from "stalled".
const SILENT_AFTER: Duration = Duration::from_secs(15);

fn activity_line(
    snapshot: &RuntimeSnapshot,
    elapsed: Duration,
    thinking: bool,
    silent: Duration,
) -> Line<'static> {
    const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let spinner = FRAMES[(elapsed.as_millis() / 100 % FRAMES.len() as u128) as usize];
    let waiting_for_model = matches!(
        snapshot.phase.as_str(),
        "" | "等待模型" | "完成" | "失败" | "已取消"
    );
    let phase = match snapshot.phase.as_str() {
        _ if waiting_for_model && thinking => "正在思考",
        _ if waiting_for_model => "正在生成回复或文件内容",
        phase => phase,
    };
    // Tools may legitimately run for a long time without model data.
    let silence = if waiting_for_model && silent >= SILENT_AFTER {
        format!(" · {}s 未收到模型数据", silent.as_secs())
    } else {
        String::new()
    };
    Line::styled(
        format!(
            "{spinner} {phase} · {}s{silence} · Ctrl+C 取消",
            elapsed.as_secs()
        ),
        Style::default().fg(if silence.is_empty() {
            Color::Cyan
        } else {
            Color::Yellow
        }),
    )
}

/// Characters of a streaming answer shown before the final result replaces it.
const PARTIAL_PREVIEW_CHARS: usize = 64_000;

/// Suggest the next step that fits the failure instead of one generic list.
fn failure_hint(error: &str, goal: bool) -> String {
    let resume = if goal {
        "/goal resume（或 /retry）继续目标"
    } else {
        "/retry 从当前状态继续"
    };
    let lower = error.to_lowercase();
    if [
        "http 401",
        "http 403",
        "api key",
        "unauthorized",
        "invalid_api_key",
        "凭证",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        format!(
            "看起来是凭证问题：F3 /key 更新 API Key，或 F2 /model 换一个厂商，然后输入 {resume}。"
        )
    } else if ["http 429", "rate limit", "限流"]
        .iter()
        .any(|n| lower.contains(n))
    {
        format!("模型服务限流：稍等片刻后输入 {resume}。")
    } else if [
        "连接失败",
        "timed out",
        "timeout",
        "读取模型响应失败",
        "读取模型流失败",
        "connection",
        "中断",
        "http 5",
    ]
    .iter()
    .any(|n| lower.contains(n))
    {
        format!(
            "网络或模型服务连接中断：输入 {resume}，已完成的操作不会重做。反复出现时请检查代理/VPN 或网络，或 F2 /model 换厂商。"
        )
    } else {
        format!("输入 {resume}；反复出现可以 F2 /model 换模型。")
    }
}

fn push<T: From<String>>(queue: &mut VecDeque<T>, value: String) {
    let mut characters = value
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    let mut value: String = characters.by_ref().take(64_000).collect();
    if characters.next().is_some() {
        value.push_str("\n[界面显示已截断]");
    }
    queue.push_back(value.into());
    while queue.len() > 200 {
        queue.pop_front();
    }
}

impl View {
    fn insert(&mut self, text: &str) {
        self.editor.insert(text);
    }
    /// Attach an image to the next message, or explain why it cannot be.
    fn attach(&mut self, snapshot: &RuntimeSnapshot, image: anyhow::Result<mako_sdk::ImageRef>) {
        let result = image.and_then(|image| {
            anyhow::ensure!(
                snapshot.supports_images,
                "当前模型 {}/{} 不支持图片输入；可按 F2 换成支持视觉的模型（如 qwen4-max），或在配置的 vision_models 中声明",
                snapshot.provider,
                snapshot.model
            );
            anyhow::ensure!(
                self.editor.images.len() < mako_sdk::image::MAX_IMAGES_PER_MESSAGE,
                "每条消息最多 {} 张图片",
                mako_sdk::image::MAX_IMAGES_PER_MESSAGE
            );
            Ok(image)
        });
        match result {
            Ok(image) => {
                self.editor.images.push(image);
                self.editor.error = None;
            }
            Err(error) => self.editor.error = Some(format!(" {error:#} ")),
        }
    }
    fn invalidate(&mut self) {
        if let Some((width, lines)) = self.rendered.take() {
            if self.scroll > 0 {
                self.anchor = Some((width, lines.len()));
            }
        }
    }
    fn goal_event(&mut self, goal: Option<mako_runtime::Goal>) {
        use mako_runtime::GoalStatus;
        let had = std::mem::replace(&mut self.has_goal, goal.is_some());
        let Some(goal) = goal else {
            self.goal_note = None;
            if had {
                push(&mut self.tools, "目标已清除".into());
            }
            return;
        };
        if goal.status == GoalStatus::Active {
            self.goal_note = None;
            if goal.turns > 1 {
                // Close the previous turn's answer before the automatic continuation.
                self.flush_thinking();
                self.invalidate();
                if !self.partial.is_empty() {
                    let partial = std::mem::take(&mut self.partial);
                    push(&mut self.messages, format!("### Mako\n\n{partial}"));
                }
                push(
                    &mut self.messages,
                    format!(
                        "### 目标模式 · 自动继续第 {}/{} 轮",
                        goal.turns, goal.max_turns
                    ),
                );
            }
            if goal.turns > 0 {
                push(&mut self.tools, format!("目标第 {} 轮", goal.turns));
            }
            return;
        }
        let label = commands::goal_status_label(goal.status);
        push(&mut self.tools, format!("目标{label}"));
        let mut note = format!(
            "**目标{label}**（{} 轮 · {} token · {} 秒）",
            goal.total_turns, goal.tokens_used, goal.elapsed_secs
        );
        if let Some(text) = &goal.note {
            note.push_str(&format!("\n\n{text}"));
        }
        self.goal_note = Some(note);
    }

    /// Append live reasoning, dropping the oldest text past the keep limit so
    /// the live tail keeps moving (amortised: trims in 8k-character batches).
    fn push_thinking(&mut self, text: &str) {
        use conversation::THINKING_KEEP_CHARS;
        self.thinking.push_str(text);
        self.thinking_chars += text.chars().count();
        if self.thinking_chars > THINKING_KEEP_CHARS + 8_000 {
            let excess = self.thinking_chars - THINKING_KEEP_CHARS;
            let cut = self
                .thinking
                .char_indices()
                .nth(excess)
                .map_or(self.thinking.len(), |(index, _)| index);
            self.thinking.drain(..cut);
            self.thinking_dropped += excess;
            self.thinking_chars = THINKING_KEEP_CHARS;
        }
    }

    /// Fold the finished step's reasoning into the conversation.
    fn flush_thinking(&mut self) {
        if !self.thinking.trim().is_empty() {
            self.invalidate();
            self.messages.push_back(Entry::Thinking(
                std::mem::take(&mut self.thinking),
                self.thinking_dropped,
            ));
        }
        self.thinking.clear();
        self.thinking_chars = 0;
        self.thinking_dropped = 0;
    }

    fn reset_conversation(&mut self, sequence: u64) {
        *self = Self {
            last_sequence: sequence,
            light: self.light,
            select_mode: self.select_mode,
            show_tools: self.show_tools,
            ..Self::default()
        };
    }

    fn show_new_session(&mut self, sequence: u64) {
        self.reset_conversation(sequence);
        push(
            &mut self.messages,
            "已创建新会话，交互授权已重置，旧会话已保留。".into(),
        );
    }

    fn event(&mut self, event: EventEnvelope) {
        if event.sequence <= self.last_sequence {
            return;
        }
        self.last_sequence = event.sequence;
        // Invalidate the Markdown cache only when messages change below.
        if !matches!(
            &event.event,
            RuntimeEvent::Progress { .. } | RuntimeEvent::PromptSuggestion { .. }
        ) {
            if let Some((width, lines)) = self.rendered.take() {
                if self.scroll > 0 {
                    self.anchor = Some((width, lines.len()));
                }
            }
        }
        if matches!(&event.event, RuntimeEvent::Progress { .. }) {
            self.last_data = Some(std::time::Instant::now());
        }
        match event.event {
            RuntimeEvent::Notice { message } => push(&mut self.messages, message),
            RuntimeEvent::SessionReset => self.show_new_session(self.last_sequence),
            RuntimeEvent::ModelChanged { provider, model } => push(
                &mut self.messages,
                format!("已切换模型：{provider}/{model}；保留对话上下文。"),
            ),
            RuntimeEvent::Started { prompt } => {
                self.suggestion_edits = None;
                self.editor.dismiss_suggestion();
                self.paused = false;
                self.started = Some(std::time::Instant::now());
                self.last_data = self.started;
                self.last_prompt = Some(prompt.clone());
                push(&mut self.messages, format!("### 你\n\n{prompt}"));
            }
            RuntimeEvent::Progress { event } => match event {
                ProgressEvent::ReasoningDelta { text } => {
                    self.invalidate();
                    self.push_thinking(&text);
                }
                ProgressEvent::ModelTextDelta { text } => {
                    // Visible answer text starts: its reasoning is complete. Empty or
                    // whitespace fragments (sent by some providers between reasoning
                    // chunks) must not split the reasoning into many pieces.
                    if text.trim().is_empty() && self.partial.is_empty() {
                        return;
                    }
                    self.flush_thinking();
                    self.invalidate();
                    let shown = self.partial.chars().count();
                    if shown < PARTIAL_PREVIEW_CHARS {
                        self.partial
                            .extend(text.chars().take(PARTIAL_PREVIEW_CHARS - shown));
                        if self.partial.chars().count() >= PARTIAL_PREVIEW_CHARS {
                            self.partial.push_str(
                                "\n\n[生成内容的预览已达 64k 字上限，后续内容仍在接收，完成后显示全文]",
                            );
                        }
                    }
                }
                ProgressEvent::ModelRetry {
                    attempt,
                    max_attempts,
                    delay_secs,
                    error,
                } => {
                    // The broken reply is discarded by the runtime and requested
                    // again; fold what was shown so it is not mistaken for the
                    // retried reply.
                    self.flush_thinking();
                    self.invalidate();
                    if !self.partial.is_empty() {
                        let partial = std::mem::take(&mut self.partial);
                        push(
                            &mut self.messages,
                            format!("未完成输出（连接中断，已作废）：\n{partial}"),
                        );
                    }
                    push(
                        &mut self.messages,
                        format!(
                            "模型连接中断：{error}\n\n{delay_secs} 秒后自动重试（第 {attempt}/{max_attempts} 次）。中断的这一轮没有执行任何工具，重试不会重复操作。"
                        ),
                    );
                    push(
                        &mut self.tools,
                        format!("连接中断，自动重试 {attempt}/{max_attempts}"),
                    );
                }
                ProgressEvent::HookNotice { event, message } => {
                    self.invalidate();
                    push(&mut self.messages, format!("Hook · {event}：{message}"));
                    push(&mut self.tools, format!("hook {event}"));
                }
                ProgressEvent::SubagentStarted { name } => {
                    self.invalidate();
                    push(
                        &mut self.messages,
                        format!("### 子代理 · {name}\n\n执行中…"),
                    );
                }
                ProgressEvent::SubagentFinished { name, success } => {
                    self.invalidate();
                    push(
                        &mut self.messages,
                        format!(
                            "子代理 {name}：{}",
                            if success { "完成" } else { "失败 / 取消" }
                        ),
                    );
                }
                ProgressEvent::ApprovalRequested { request } => {
                    push(&mut self.tools, format!("等待审批：{}", request.tool_name))
                }
                ProgressEvent::ApprovalResolved { decision, .. } => push(
                    &mut self.tools,
                    format!(
                        "审批结果：{}",
                        match decision {
                            Some(ApprovalDecision::AllowOnce) => "仅本次允许",
                            Some(ApprovalDecision::AllowSession) => "本次会话允许同类操作",
                            Some(ApprovalDecision::Deny) => "拒绝",
                            None => "已取消",
                        }
                    ),
                ),
                ProgressEvent::ContextCompacted { report } => {
                    self.invalidate();
                    push(
                        &mut self.messages,
                        format!(
                            "上下文已{}压缩：约 {} → {} token（裁剪 {} 条工具输出，摘要 {} 条消息）",
                            if report.manual { "手动" } else { "自动" },
                            report.before_tokens,
                            report.after_tokens,
                            report.pruned_tool_results,
                            report.summarized_messages
                        ),
                    );
                }
                ProgressEvent::TodosUpdated { todos } => {
                    self.invalidate();
                    push(&mut self.messages, todo_text(&todos));
                }
                ProgressEvent::PlanModeChanged { enabled } => {
                    self.plan_mode = enabled;
                    push(
                        &mut self.tools,
                        if enabled {
                            "进入计划模式"
                        } else {
                            "退出计划模式"
                        }
                        .into(),
                    );
                }
                ProgressEvent::CodeModeChanged { enabled } => push(
                    &mut self.tools,
                    if enabled {
                        "打开 Code Mode"
                    } else {
                        "关闭 Code Mode"
                    }
                    .into(),
                ),
                ProgressEvent::PlanProposed { .. } => self.plan_pending = true,
                ProgressEvent::TeamModeChanged { enabled } => {
                    if !enabled {
                        self.team_tasks.clear();
                    }
                    push(
                        &mut self.tools,
                        if enabled {
                            "开启团队模式"
                        } else {
                            "关闭团队模式"
                        }
                        .into(),
                    );
                }
                ProgressEvent::TeamUpdated { team } => {
                    // Status bar reads members from the snapshot; show task list changes here.
                    if team.tasks != self.team_tasks {
                        self.team_tasks = team.tasks.clone();
                        if !team.tasks.is_empty() {
                            self.invalidate();
                            push(&mut self.messages, team.task_text());
                        }
                    }
                }
                ProgressEvent::TeamMessage { from, to, text } => {
                    self.flush_thinking();
                    if !self.partial.is_empty() {
                        let partial = std::mem::take(&mut self.partial);
                        push(&mut self.messages, format!("### Mako\n\n{partial}"));
                    }
                    self.invalidate();
                    let title = match (from.as_str(), to.as_str()) {
                        ("lead", to) => format!("团队 · lead → {to}"),
                        (from, "lead") => format!("团队 · {from} 汇报"),
                        (from, to) => format!("团队 · {from} → {to}"),
                    };
                    let mut body: String = text.chars().take(3000).collect();
                    if body.len() < text.len() {
                        body.push_str("\n…");
                    }
                    push(&mut self.messages, format!("### {title}\n\n{body}"));
                }
                ProgressEvent::TeammateActivity { name, text } => {
                    push(&mut self.tools, format!("[{name}] {text}"))
                }
                ProgressEvent::GoalUpdated { goal } => self.goal_event(goal),
                ProgressEvent::GoalTurnFinished { text, .. } => {
                    // Streamed text is already on screen; otherwise show the answer now.
                    self.flush_thinking();
                    self.invalidate();
                    let partial = std::mem::take(&mut self.partial);
                    let text = if partial.is_empty() { text } else { partial };
                    if !text.trim().is_empty() {
                        push(&mut self.messages, format!("### Mako\n\n{text}"));
                    }
                }
                // Read from the snapshot by the status bar.
                ProgressEvent::ContextUsage { .. } => {}
                ProgressEvent::SteeringQueued { .. } => {
                    push(&mut self.tools, "已插话，等待下一步送达".into())
                }
                ProgressEvent::SteeringDelivered { text } => {
                    if !self.partial.is_empty() {
                        push(&mut self.messages, std::mem::take(&mut self.partial));
                    }
                    self.invalidate();
                    push(&mut self.messages, format!("### 你（插话）\n\n{text}"));
                }
                ProgressEvent::SteeringDropped { texts } => {
                    self.invalidate();
                    push(
                        &mut self.messages,
                        format!(
                            "以下 {} 条插话未送达（任务已结束），已放回输入框。",
                            texts.len()
                        ),
                    );
                    if self.editor.is_empty() {
                        self.editor.insert(&texts.join("\n\n"));
                    }
                }
                ProgressEvent::StepStarted { step } => {
                    self.flush_thinking();
                    if !self.partial.is_empty() {
                        self.invalidate();
                        let partial = std::mem::take(&mut self.partial);
                        push(&mut self.messages, format!("### Mako\n\n{partial}"));
                    }
                    push(&mut self.tools, format!("第 {step} 轮模型调用"))
                }
                ProgressEvent::ToolStarted {
                    name,
                    arguments,
                    call_id,
                } => {
                    self.flush_thinking();
                    self.invalidate();
                    push(&mut self.tools, format!("▶ {name}"));
                    self.messages
                        .push_back(Entry::Tool(ToolEntry::started(call_id, name, &arguments)));
                }
                ProgressEvent::ToolFinished {
                    name,
                    result,
                    call_id,
                } => {
                    let (ok, text) = tool_output::result_text(&name, &result);
                    self.invalidate();
                    push(&mut self.details, text.clone());
                    push(
                        &mut self.tools,
                        format!("{name}: {}", if ok { "成功" } else { "失败 / 已拒绝" }),
                    );
                    let started = self
                        .messages
                        .iter_mut()
                        .rev()
                        .find_map(|entry| match entry {
                            Entry::Tool(tool) if tool.call_id == call_id => Some(tool),
                            _ => None,
                        });
                    if let Some(tool) = started {
                        tool.finish(ok, &result, text);
                    } else if !(ok && matches!(name.as_str(), "update_todos" | "present_plan")) {
                        // No start event (planning tools, denials before execution):
                        // todos and plans render themselves, so only failures show here.
                        let mut tool = ToolEntry::started(call_id, name, "{}");
                        tool.finish(ok, &result, text);
                        self.messages.push_back(Entry::Tool(tool));
                    }
                }
            },
            RuntimeEvent::Completed { result } => {
                self.suggestion_edits = Some(self.editor.edits);
                self.flush_thinking();
                self.partial.clear();
                if result.steps > 0 && !result.paused {
                    self.last_answer = Some(result.text.clone());
                }
                self.paused = result.paused;
                let hint = if std::mem::take(&mut self.plan_pending) {
                    "\n\n---\n计划模式：输入 /approve [补充说明] 按此计划执行，直接输入意见继续修改计划，/plan off 退出。"
                } else {
                    ""
                };
                push(
                    &mut self.messages,
                    format!("### Mako · {} 轮\n\n{}{hint}", result.steps, result.text),
                );
                if let Some(note) = self.goal_note.take() {
                    push(&mut self.messages, note);
                }
            }
            RuntimeEvent::Failed { error } => {
                self.flush_thinking();
                self.plan_pending = false;
                if !self.partial.is_empty() {
                    push(
                        &mut self.messages,
                        format!("未完成输出：\n{}", std::mem::take(&mut self.partial)),
                    );
                }
                match self.goal_note.take() {
                    // The goal note already carries the error; one message, and
                    // a hint that resumes the goal rather than a plain step.
                    Some(note) => push(
                        &mut self.messages,
                        format!("{note}\n\n{}", failure_hint(&error, true)),
                    ),
                    None => push(
                        &mut self.messages,
                        format!("错误：{error}\n\n{}", failure_hint(&error, false)),
                    ),
                }
            }
            RuntimeEvent::Cancelled => {
                self.flush_thinking();
                self.plan_pending = false;
                // Keep what the user already saw instead of making it disappear.
                if !self.partial.is_empty() {
                    let partial = std::mem::take(&mut self.partial);
                    push(
                        &mut self.messages,
                        format!("### Mako · 已中断\n\n{partial}"),
                    );
                }
                match self.goal_note.take() {
                    Some(note) => push(
                        &mut self.messages,
                        format!("任务已取消；已完成的操作不会回滚。\n\n{note}"),
                    ),
                    None => push(
                        &mut self.messages,
                        "任务已取消；已完成的操作不会回滚。输入 /retry 可从当前状态继续。".into(),
                    ),
                }
            }
            RuntimeEvent::Closed => {}
            RuntimeEvent::PromptSuggestion { text, usage } => {
                if self.suggestion_edits.take() == Some(self.editor.edits) && !self.paused {
                    self.editor.set_suggestion(text);
                }
                push(&mut self.tools, suggestion_cost(&usage));
            }
        }
    }

    fn scroll_by(&mut self, up: bool, amount: usize, tools: bool) {
        let (offset, max) = if tools {
            (&mut self.tool_scroll, self.tool_scroll_max)
        } else {
            (&mut self.scroll, self.scroll_max)
        };
        *offset = if up {
            offset.saturating_add(amount).min(max)
        } else {
            offset.saturating_sub(amount)
        };
    }

    fn draw(&mut self, frame: &mut Frame, title: &str, snapshot: &RuntimeSnapshot) {
        if let Some(request) = &snapshot.pending_approval {
            frame.render_widget(ratatui::widgets::Clear, frame.area());
            let teammate = snapshot.team.as_ref().is_some_and(|team| {
                team.members
                    .iter()
                    .any(|m| request.actor.as_deref() == Some(m.name.as_str()))
            });
            self.approval.draw(frame, request, teammate);
            return;
        }
        if let Some(body) = &self.popup {
            frame.render_widget(ratatui::widgets::Clear, frame.area());
            let area = frame.area();
            let lines = wrapped(body, area.width.saturating_sub(2).into());
            let height = usize::from(area.height.saturating_sub(2));
            self.popup_scroll = self.popup_scroll.min(lines.len().saturating_sub(height));
            frame.render_widget(
                Paragraph::new(Text::from(
                    lines
                        .into_iter()
                        .skip(self.popup_scroll)
                        .take(height)
                        .collect::<Vec<_>>(),
                ))
                .block(Block::bordered().title(" 详情 · Esc 关闭 · PgUp/PgDn/滚轮 ")),
                area,
            );
            return;
        }
        if self.light {
            frame.render_widget(
                Block::default().style(Style::default().fg(Color::Black).bg(Color::White)),
                frame.area(),
            );
        }
        let areas = Layout::vertical([
            Constraint::Length(4),
            Constraint::Min(1),
            Constraint::Length((self.editor.lines() as u16 + 2).clamp(3, 8)),
            Constraint::Length(1),
        ])
        .split(frame.area());
        let status = if snapshot.pending_approval.is_some() {
            "等待权限审批"
        } else {
            match snapshot.status {
                RuntimeStatus::Idle => "就绪",
                RuntimeStatus::Running => "执行中",
                RuntimeStatus::Completed => "已完成",
                RuntimeStatus::Failed => "失败",
                RuntimeStatus::Cancelled => "已取消",
                RuntimeStatus::Closed => "已关闭",
            }
        };
        let permission = |allowed| {
            if allowed {
                "已授权"
            } else if snapshot.approvals_enabled {
                "询问"
            } else {
                "禁用"
            }
        };
        let elapsed = if snapshot.status == RuntimeStatus::Running {
            format!(
                " · {}s",
                self.started.map(|s| s.elapsed().as_secs()).unwrap_or(0)
            )
        } else {
            String::new()
        };
        let mut second = vec![ratatui::text::Span::raw(format!(
            " · 写入:{} 命令:{} · {}{elapsed}",
            permission(snapshot.permissions.write),
            permission(snapshot.permissions.shell),
            snapshot.phase
        ))];
        if let Some(usage) = &snapshot.context {
            let (label, color) = context_label(usage);
            second.push(ratatui::text::Span::raw(" · "));
            second.push(ratatui::text::Span::styled(
                label,
                Style::default().fg(color),
            ));
            if let Some(label) = cache_label(&usage.cache) {
                second.push(ratatui::text::Span::raw(" · "));
                second.push(ratatui::text::Span::styled(
                    label,
                    Style::default().fg(Color::Green),
                ));
            }
        }
        // Reserve the actual status width before shortening the workspace path,
        // so long paths cannot push the context indicator off the screen.
        let max = usize::from(areas[0].width.saturating_sub(2))
            .saturating_sub(Line::from(second.clone()).width());
        let root = snapshot.workspace.to_string_lossy();
        let root = if root.width() > max {
            if max == 0 {
                String::new()
            } else {
                let mut width = 1; // The leading ellipsis.
                let tail: String = root
                    .chars()
                    .rev()
                    .take_while(|c| {
                        width += c.width().unwrap_or(0);
                        width <= max
                    })
                    .collect();
                format!("…{}", tail.chars().rev().collect::<String>())
            }
        } else {
            root.into_owned()
        };
        second.insert(0, ratatui::text::Span::raw(root));
        frame.render_widget(
            Paragraph::new(Text::from(vec![
                Line::raw(format!(
                    "{status}{}{}{} · #{} · {title}",
                    if self.plan_mode {
                        " · 计划模式".to_owned()
                    } else {
                        goal_badge(snapshot.goal.as_deref())
                    },
                    team_label(snapshot),
                    if snapshot.code_mode {
                        " · Code Mode"
                    } else {
                        ""
                    },
                    snapshot.run_id,
                )),
                Line::from(second),
            ]))
            .style(Style::default().fg(Color::Cyan))
            .block(Block::bordered().title(" Mako ")),
            areas[0],
        );
        let panels = Layout::horizontal(if self.show_tools && frame.area().width >= 110 {
            [Constraint::Percentage(72), Constraint::Percentage(28)]
        } else {
            [Constraint::Percentage(100), Constraint::Length(0)]
        })
        .split(areas[1]);
        self.tool_column = panels[1].x;
        if panels[1].width == 0 {
            self.tools_focused = false;
        }
        let busy = snapshot.status == RuntimeStatus::Running;
        let conversation =
            Layout::vertical([Constraint::Min(1), Constraint::Length(u16::from(busy))])
                .split(panels[0]);
        if busy {
            let elapsed = self.started.map(|at| at.elapsed()).unwrap_or_default();
            frame.render_widget(
                Paragraph::new(activity_line(
                    snapshot,
                    elapsed,
                    !self.thinking.is_empty(),
                    self.last_data.map(|at| at.elapsed()).unwrap_or_default(),
                )),
                conversation[1],
            );
        }
        let width = conversation[0].width.saturating_sub(2);
        if self
            .rendered
            .as_ref()
            .is_none_or(|(cached, _)| *cached != width)
        {
            self.rendered = Some((
                width,
                render_conversation(
                    &self.messages,
                    (&self.thinking, self.thinking_dropped),
                    &self.partial,
                    usize::from(width),
                    self.expand_tools,
                ),
            ));
            if let Some((old_width, old_length)) = self.anchor.take() {
                if old_width == width && self.scroll > 0 {
                    // Keep the lines being read in place when content below
                    // grows *or shrinks* (scroll counts from the bottom).
                    let new_length = self.rendered.as_ref().unwrap().1.len();
                    self.scroll = (self.scroll + new_length).saturating_sub(old_length).max(1);
                }
            }
        }
        if let Some(query) = self.search.take() {
            let lines = &self.rendered.as_ref().unwrap().1;
            if let Some(index) = lines.iter().position(|line| {
                line.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
                    .to_lowercase()
                    .contains(&query.to_lowercase())
            }) {
                self.scroll = lines.len().saturating_sub(
                    index + usize::from(conversation[0].height.saturating_sub(2)) / 2,
                );
            } else {
                push(&mut self.tools, format!("未找到：{query}"));
            }
        }
        let lines = &self.rendered.as_ref().unwrap().1;
        self.scroll_max = lines
            .len()
            .saturating_sub(usize::from(conversation[0].height.saturating_sub(2)));
        self.scroll = self.scroll.min(self.scroll_max);
        let label = if self.scroll == 0 {
            if self.tools_focused {
                " 对话 "
            } else {
                " 对话 · 最新 · 焦点 "
            }
        } else {
            " 对话 · 阅读历史，End 返回最新 "
        };
        render_lines(frame, conversation[0], label, lines, self.scroll);
        let logs = self.tools.iter().cloned().collect::<Vec<_>>().join("\n");
        let log_lines = wrapped(&logs, usize::from(panels[1].width.saturating_sub(2)));
        self.tool_scroll_max = log_lines
            .len()
            .saturating_sub(usize::from(panels[1].height.saturating_sub(2)));
        self.tool_scroll = self.tool_scroll.min(self.tool_scroll_max);
        if panels[1].width > 0 {
            render_lines(
                frame,
                panels[1],
                if self.tools_focused {
                    " 执行记录 · 焦点 "
                } else {
                    " 执行记录 "
                },
                &log_lines,
                self.tool_scroll,
            );
        }
        self.editor
            .draw(frame, areas[2], snapshot.status == RuntimeStatus::Running);
        frame.render_widget(
            Paragraph::new(
                if self.select_mode {
                    "选择模式：用鼠标拖选文字复制 · 滚轮 / ↑↓ 滚动对话 · F6 返回".to_owned()
                } else {
                    format!(
                        "Enter 发送 · Shift+Enter 换行 · Ctrl+O {}工具详情 · F6 选择复制 · F2 模型 · F3 Key · F4 日志 · Ctrl+Q 退出",
                        if self.expand_tools { "收起" } else { "展开" }
                    )
                },
            ),
            areas[3],
        );
        let text = self.editor.text();
        if text.starts_with('/') && !text.contains(' ') && frame.area().height >= 20 {
            let names = commands::NAMES
                .iter()
                .filter(|name| name.starts_with(text.as_str()))
                .copied()
                .collect::<Vec<_>>()
                .join("  ");
            if !names.is_empty() {
                let area = ratatui::layout::Rect::new(
                    areas[2].x,
                    areas[2].y.saturating_sub(3),
                    areas[2].width,
                    3,
                );
                frame.render_widget(ratatui::widgets::Clear, area);
                frame.render_widget(
                    Paragraph::new(names)
                        .wrap(ratatui::widgets::Wrap { trim: false })
                        .block(Block::bordered().title(" 命令 · Tab 补全 · F1 完整列表 ")),
                    area,
                );
            }
        }
    }
}

fn render_conversation(
    messages: &VecDeque<Entry>,
    (thinking, dropped): (&str, usize),
    partial: &str,
    width: usize,
    expand_tools: bool,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        match message {
            Entry::Text(text) => lines.extend(wrap_styled(markdown(text), width)),
            Entry::Thinking(text, dropped) => lines.extend(conversation::thinking_lines(
                text,
                *dropped,
                expand_tools,
                false,
                width,
            )),
            Entry::Tool(tool) => {
                lines.extend(wrap_styled(Text::from(tool.header(expand_tools)), width));
                if expand_tools {
                    lines.extend(wrap_styled(markdown(&tool.body()), width));
                }
            }
        }
        // Consecutive folded tool calls read as one compact list.
        let folded = |entry: Option<&Entry>| {
            matches!(entry, Some(Entry::Tool(_) | Entry::Thinking(..))) && !expand_tools
        };
        if !(folded(Some(message)) && folded(messages.get(index + 1))) {
            lines.push(Line::raw(""));
        }
    }
    if !thinking.trim().is_empty() {
        lines.extend(conversation::thinking_lines(
            thinking,
            dropped,
            expand_tools,
            true,
            width,
        ));
    }
    if !partial.is_empty() {
        lines.extend(wrap_styled(
            markdown(&format!("### Mako · 生成中\n\n{partial}")),
            width,
        ));
    }
    lines
}

fn wrapped(text: &str, width: usize) -> Vec<Line<'static>> {
    wrap_styled(Text::raw(text), width)
}

// Reuse the library parser/styles, adapting its source-like code framing.
fn markdown(source: &str) -> Text<'_> {
    let mut text = tui_markdown::from_str(source);
    let mut code = false;
    for line in &mut text.lines {
        if let Some(first) = line.spans.first_mut() {
            if let Some(language) = first.content.strip_prefix("```") {
                let label = if code {
                    "└────────────────".to_owned()
                } else {
                    format!(
                        "┌ {}",
                        if language.is_empty() {
                            "code"
                        } else {
                            language
                        }
                    )
                };
                *line = Line::styled(label, Style::default().fg(Color::DarkGray));
                code = !code;
            } else if !code && first.content.trim().chars().all(|c| c == '#') {
                first.content = "".into();
            }
        }
        if code {
            line.style = line.style.fg(Color::White).bg(Color::Rgb(25, 29, 37));
        }
    }
    text
}

// Wrap the mature Markdown renderer's styled spans without dropping CJK widths or styles.
fn wrap_styled(text: Text<'_>, width: usize) -> Vec<Line<'static>> {
    use ratatui::text::Span;
    let width = width.max(1);
    let mut lines = Vec::new();
    for source in text.lines {
        let mut spans: Vec<Span<'static>> = vec![];
        let mut columns = 0;
        for span in source.spans {
            let style = source.style.patch(span.style);
            for character in span.content.chars() {
                let character = if character.is_control() {
                    ' '
                } else {
                    character
                };
                let size = character.width().unwrap_or(0);
                if columns + size > width && !spans.is_empty() {
                    lines.push(Line::from(std::mem::take(&mut spans)));
                    columns = 0;
                }
                if let Some(last) = spans.last_mut().filter(|s| s.style == style) {
                    last.content.to_mut().push(character);
                } else {
                    spans.push(Span::styled(character.to_string(), style));
                }
                columns += size;
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn render_lines(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    title: &str,
    lines: &[Line<'static>],
    offset: usize,
) {
    let block = Block::default().borders(Borders::ALL).title(title);
    let height = usize::from(block.inner(area).height);
    let start = lines.len().saturating_sub(height).saturating_sub(offset);
    let visible: Vec<_> = lines.iter().skip(start).take(height).cloned().collect();
    frame.render_widget(Paragraph::new(Text::from(visible)).block(block), area);
}

pub(crate) async fn read_terminal_event() -> io::Result<Event> {
    loop {
        if crossterm::event::poll(Duration::ZERO)? {
            return crossterm::event::read();
        }
        tokio::time::sleep(Duration::from_millis(16)).await;
    }
}

#[derive(Clone, Copy)]
pub enum SettingsKind {
    Model,
    Credential,
}

/// DECSET 1007 "alternate scroll": while the mouse is not captured, the terminal
/// sends ↑/↓ for wheel turns on the alternate screen instead of scrolling its own
/// scrollback (which would show the shell output from before Mako started).
const ALTERNATE_SCROLL_ON: &str = "\x1b[?1007h";
const ALTERNATE_SCROLL_OFF: &str = "\x1b[?1007l";

/// F6 select mode: release the mouse so the terminal can drag-select text, but
/// keep the wheel scrolling Mako's conversation through alternate scroll.
fn set_select_mode(view: &mut View, on: bool) -> Result<()> {
    view.select_mode = on;
    if on {
        execute!(
            io::stdout(),
            DisableMouseCapture,
            crossterm::style::Print(ALTERNATE_SCROLL_ON)
        )?;
    } else {
        execute!(
            io::stdout(),
            crossterm::style::Print(ALTERNATE_SCROLL_OFF),
            EnableMouseCapture
        )?;
    }
    Ok(())
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        keyboard::disable();
        let _ = execute!(
            io::stdout(),
            DisableBracketedPaste,
            DisableMouseCapture,
            crossterm::style::Print(ALTERNATE_SCROLL_OFF)
        );
        ratatui::restore();
    }
}

async fn configure<F, Fut>(
    terminal: &mut ratatui::DefaultTerminal,
    runtime: &RuntimeHandle,
    view: &mut View,
    title: &mut String,
    settings: &mut F,
    kind: SettingsKind,
) -> Result<()>
where
    F: FnMut(RuntimeHandle, SettingsKind) -> Fut,
    Fut: Future<Output = Result<Option<String>>>,
{
    if runtime.snapshot().status == RuntimeStatus::Running {
        view.editor.error = Some("请先完成或取消当前任务，再切换模型或 Key。草稿已保留。".into());
        push(
            &mut view.tools,
            "请先完成或取消当前任务，再切换模型或更新 Key。".into(),
        );
        return Ok(());
    }
    let result = settings(runtime.clone(), kind).await;
    crossterm::terminal::enable_raw_mode()?;
    execute!(
        io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        EnableBracketedPaste,
        EnableMouseCapture
    )?;
    keyboard::enable();
    set_select_mode(view, false)?;
    terminal.clear()?;
    match result {
        Ok(Some(updated)) => *title = updated,
        Ok(None) => {}
        Err(error) => {
            view.invalidate();
            push(&mut view.messages, format!("设置未完成：{error}"));
        }
    }
    Ok(())
}

/// Status bar badge for the goal: shown while it runs or waits to be resumed.
fn goal_badge(goal: Option<&mako_runtime::Goal>) -> String {
    use mako_runtime::GoalStatus;
    match goal {
        Some(goal) if goal.status == GoalStatus::Active => {
            format!(" · 目标 {}/{} 轮", goal.turns, goal.max_turns)
        }
        Some(goal) if goal.status != GoalStatus::Complete => {
            format!(" · 目标{}", commands::goal_status_label(goal.status))
        }
        _ => String::new(),
    }
}

fn restore_transcript(view: &mut View, runtime: &RuntimeHandle) -> Result<()> {
    for entry in runtime.transcript()? {
        if let Some(name) = entry.role.strip_prefix("tool:") {
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.content) {
                let (ok, text) = tool_output::result_text(name, &value);
                let mut tool = ToolEntry::started(String::new(), name.into(), "{}");
                tool.finish(ok, &value, text.clone());
                view.messages.push_back(Entry::Tool(tool));
                push(&mut view.details, text);
            }
        } else {
            if entry.role == "assistant" {
                view.last_answer = Some(entry.content.clone());
            }
            push(
                &mut view.messages,
                format!(
                    "### {}\n\n{}",
                    match entry.role.as_str() {
                        "user" => "你",
                        "goal" => "目标模式（自动）",
                        _ => "Mako",
                    },
                    entry.content
                ),
            );
        }
    }
    Ok(())
}

/// Run the terminal frontend and wait for runtime cleanup before restoring the terminal.
pub async fn run(runtime: RuntimeHandle, title: &str) -> Result<()> {
    run_configurable(runtime, title, |_, _| async {
        anyhow::bail!("此宿主未提供设置入口")
    })
    .await
}

pub async fn run_configurable<F, Fut>(
    runtime: RuntimeHandle,
    title: &str,
    mut settings: F,
) -> Result<()>
where
    F: FnMut(RuntimeHandle, SettingsKind) -> Fut,
    Fut: Future<Output = Result<Option<String>>>,
{
    let mut title = title.to_owned();
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    let mut terminal = ratatui::try_init()?;
    terminal.clear()?;
    let _restore = Restore;
    execute!(io::stdout(), EnableBracketedPaste, EnableMouseCapture)?;
    keyboard::enable();
    let mut events = runtime.subscribe();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    let mut view = View::default();
    if let Some(notice) = runtime.snapshot().notice {
        push(&mut view.messages, notice);
    }
    if let Ok(project) = runtime.project() {
        push(
            &mut view.messages,
            format!(
                "已加载 {} 份指令、{} 条规则、{} 个 skills、{} 个 subagents。/project 查看来源，/help 查看操作。",
                project.instructions.len(),
                project.rules.len(),
                project.skills.len(),
                project.agents.len()
            ),
        );
        if !project.warnings.is_empty() {
            push(
                &mut view.messages,
                format!(
                    "项目配置有 {} 项诊断：\n{}\n/project 查看详情；修正后 /reload。",
                    project.warnings.len(),
                    project
                        .warnings
                        .iter()
                        .take(3)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
            );
        }
    }
    restore_transcript(&mut view, &runtime)?;
    push(
        &mut view.messages,
        if runtime.snapshot().approvals_enabled {
            "输入编码任务开始执行。写文件、执行命令前会在界面中询问权限，无需重启。".into()
        } else {
            "输入编码任务开始执行。权限由宿主预授权配置决定。".into()
        },
    );
    let mut rendered_at: Option<std::time::Instant> = None;
    let result: Result<()> = async {
        loop {
            if rendered_at.is_none_or(|at|at.elapsed()>=Duration::from_millis(33)) {
                terminal.draw(|frame| view.draw(frame, &title, &runtime.snapshot()))?;
                rendered_at=Some(std::time::Instant::now());
            }
            tokio::select! {
                _ = tick.tick() => {},
                event = events.recv() => match event {
                    Ok(event) => view.event(event),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        let snapshot = runtime.snapshot();
                        view.invalidate();
                        if snapshot.status!=RuntimeStatus::Running {view.partial.clear();}
                        view.last_sequence = snapshot.sequence;
                        push(&mut view.tools, format!("跳过 {skipped} 条过期事件，已同步状态：{:?}",snapshot.status));
                        if let Some(result) = snapshot.last_result { push(&mut view.messages,result.text); }
                        if let Some(error) = snapshot.last_error { push(&mut view.messages,error); }
                    },
                    Err(_) => break,
                },
                event = read_terminal_event() => {
                    let event = event?;
                    if let Some(request) = runtime.snapshot().pending_approval {
                        view.approval.sync(&request);
                        match event {
                            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                                KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {runtime.cancel(request.run_id);},
                                KeyCode::Esc => {runtime.approve(request.run_id,request.approval_id,ApprovalDecision::Deny);},
                                KeyCode::Enter => {runtime.approve(request.run_id,request.approval_id,view.approval.decision());},
                                KeyCode::Char('1') => view.approval.select(0),
                                KeyCode::Char('2') => view.approval.select(1),
                                KeyCode::Char('3') => view.approval.select(2),
                                KeyCode::Right | KeyCode::Tab => view.approval.next(),
                                KeyCode::Left | KeyCode::BackTab => view.approval.previous(),
                                KeyCode::PageDown | KeyCode::Down => view.approval.scroll(true,10),
                                KeyCode::PageUp | KeyCode::Up => view.approval.scroll(false,10),
                                _=>{},
                            },
                            Event::Mouse(mouse) => match mouse.kind {
                                MouseEventKind::ScrollDown => view.approval.scroll(true,3),
                                MouseEventKind::ScrollUp => view.approval.scroll(false,3),
                                _=>{},
                            },
                            _=>{},
                        }
                        continue;
                    }
                    if view.popup.is_some() {
                        match event {
                            Event::Key(key)=>match key.code {
                                KeyCode::Esc|KeyCode::F(1)|KeyCode::F(5)=>{view.popup=None;view.confirming_undo=false;},
                                KeyCode::Char('y'|'Y') if view.confirming_undo && key.kind==KeyEventKind::Press=>{
                                    view.confirming_undo=false;
                                    view.popup=None;
                                    view.invalidate();
                                    let note=match runtime.undo_file(true) {
                                        Ok(description)=>format!("已撤销：{description}。后续任务请重新读取文件。"),
                                        Err(error)=>format!("撤销失败：{error:#}"),
                                    };
                                    push(&mut view.messages,note);
                                },
                                KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL)=>break,
                                KeyCode::PageDown|KeyCode::Down=>view.popup_scroll=view.popup_scroll.saturating_add(10),
                                KeyCode::PageUp|KeyCode::Up=>view.popup_scroll=view.popup_scroll.saturating_sub(10),
                                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL)=>{runtime.cancel(runtime.snapshot().run_id);},
                                _=>{},
                            },
                            Event::Mouse(mouse)=>match mouse.kind {MouseEventKind::ScrollDown=>view.popup_scroll=view.popup_scroll.saturating_add(3),MouseEventKind::ScrollUp=>view.popup_scroll=view.popup_scroll.saturating_sub(3),_=>{}},
                            _=>{},
                        }
                        continue;
                    }
                    match event {
                        // A dragged-in image file arrives as a pasted path: attach it.
                        Event::Paste(text) => {
                            let snapshot = runtime.snapshot();
                            match mako_sdk::image::pasted_image_paths(&text, &snapshot.workspace) {
                                Some(paths) => for path in paths { view.attach(&snapshot, mako_sdk::ImageRef::from_file(&path)); },
                                None => view.insert(&text),
                            }
                        },
                        Event::Mouse(mouse) => match mouse.kind {
                            MouseEventKind::ScrollUp => view.scroll_by(true,3,mouse.column >= view.tool_column),
                            MouseEventKind::ScrollDown => view.scroll_by(false,3,mouse.column >= view.tool_column),
                            _=>{},
                        },
                        Event::Key(key) if key.kind != KeyEventKind::Release => {
                            let snapshot = runtime.snapshot();
                            match key.code {
                                KeyCode::Char('q') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                    // Quitting cancels the run; ask for a second press first.
                                    if snapshot.status != RuntimeStatus::Running || view.quit_armed.is_some_and(|at| at.elapsed() < Duration::from_secs(2)) { break; }
                                    view.quit_armed = Some(std::time::Instant::now());
                                    view.editor.error = Some("任务执行中，2 秒内再按一次 Ctrl+Q 退出（会取消当前任务）".into());
                                },
                                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                    if snapshot.status == RuntimeStatus::Running { runtime.cancel(snapshot.run_id); } else { view.editor.clear(); }
                                },
                                KeyCode::Char('o') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                                    view.expand_tools = !view.expand_tools;
                                    view.invalidate();
                                },
                                // Ctrl+V, or Alt+V where the terminal keeps Ctrl+V for text paste.
                                KeyCode::Char('v'|'V') if key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                                    let image = match tokio::time::timeout(Duration::from_secs(5), tokio::task::spawn_blocking(mako_sdk::image::read_clipboard_image)).await {
                                        Ok(Ok(image)) => image,
                                        Ok(Err(error)) => Err(error.into()),
                                        Err(_) => Err(anyhow::anyhow!("读取剪贴板超时")),
                                    };
                                    view.attach(&snapshot, image);
                                },
                                KeyCode::F(6) => { let on = !view.select_mode; set_select_mode(&mut view, on)?; },
                                // Select mode: the terminal turns the wheel into ↑/↓ (alternate scroll),
                                // so they scroll the conversation instead of recalling input history.
                                KeyCode::Up | KeyCode::Down if view.select_mode => view.scroll_by(key.code == KeyCode::Up, 3, view.tools_focused),
                                KeyCode::F(2) | KeyCode::F(3) => {
                                    let kind=if key.code==KeyCode::F(2){SettingsKind::Model}else{SettingsKind::Credential};
                                    configure(&mut terminal,&runtime,&mut view,&mut title,&mut settings,kind).await?;
                                },
                                KeyCode::F(1)=>{view.popup=Some(commands::help());view.popup_scroll=0;},
                                KeyCode::F(5)=>{view.popup=Some(view.details.iter().cloned().collect::<Vec<_>>().join("\n\n"));view.popup_scroll=0;},
                                KeyCode::Tab | KeyCode::Right if view.editor.suggestion().is_some() && view.editor.is_empty() => { view.editor.accept_suggestion(); },
                                KeyCode::Esc if view.editor.suggestion().is_some() => view.editor.dismiss_suggestion(),
                                KeyCode::Tab if view.editor.text().starts_with('/')=>{let text=view.editor.text();if let Some(name)=commands::NAMES.iter().find(|name|name.starts_with(text.as_str())) {let name=name.to_string();view.editor.clear();view.insert(&format!("{name} "));}},
                                KeyCode::F(4) => {view.show_tools= !view.show_tools;view.tools_focused=false;},
                                KeyCode::Tab if view.show_tools => view.tools_focused = !view.tools_focused,
                                KeyCode::Esc => { if view.editor.text().starts_with('/'){view.editor.clear();}else{runtime.cancel(snapshot.run_id);} },
                                // New line: Shift+Enter (kitty keyboard protocol / Windows), Alt+Enter,
                                // Ctrl+J (works in every terminal), or `\` + Enter (docs/multiline-input).
                                KeyCode::Enter if key.modifiers.intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) => view.insert("\n"),
                                KeyCode::Char('j') if key.modifiers.contains(KeyModifiers::CONTROL) => view.insert("\n"),
                                KeyCode::Enter if view.editor.backslash_before_cursor() => view.editor.continue_line(),
                                KeyCode::Enter if view.editor.is_empty() && view.editor.images.is_empty() && view.paused && snapshot.status != RuntimeStatus::Running => {
                                    if let Err(error) = runtime.continue_run() { view.editor.error = Some(error.to_string()); }
                                },
                                KeyCode::Enter if !view.editor.is_empty() || !view.editor.images.is_empty() => {
                                    let prompt = view.editor.text();
                                    match prompt.trim() {
                                        "/model" | "/key" => {
                                            let kind=if prompt.trim()=="/model"{SettingsKind::Model}else{SettingsKind::Credential};
                                            configure(&mut terminal,&runtime,&mut view,&mut title,&mut settings,kind).await?;
                                            view.editor.clear();
                                        },
                                        text if snapshot.status == RuntimeStatus::Running && text.starts_with('/') && !commands::allowed_while_running(text) => {
                                            let name = text.split_whitespace().next().unwrap_or(text);
                                            view.editor.error = Some(format!("{name} 要等当前任务结束后才能用；Esc / Ctrl+C 可取消当前任务。草稿已保留"));
                                        },
                                        "/new"=>{
                                            // Apply the reset before reading another key. The queued
                                            // SessionReset has this same sequence and will be ignored.
                                            match runtime.new_session() {
                                                Ok(())=>view.show_new_session(runtime.snapshot().sequence),
                                                Err(error)=>view.editor.error=Some(format!("创建会话失败：{error:#}")),
                                            }
                                        },
                                        "/undo"=>{
                                            view.editor.clear();
                                            match runtime.undo_file(false) {
                                                Ok(description)=>{
                                                    view.confirming_undo=true;
                                                    view.popup_scroll=0;
                                                    view.popup=Some(format!("撤销文件操作\n\n{description}\n\n按 Y 确认，Esc 取消。只撤销这一次文件操作，不撤销命令或其他文件。"));
                                                }
                                                Err(error)=>view.editor.error=Some(format!("{error:#}")),
                                            }
                                        },
                                        "/resume"=>{
                                            view.editor.clear();
                                            match sessions::pick(&mut terminal,&runtime).await {
                                                Ok(true)=>{
                                                    // Skip stale queued events from the old session, including the reset event.
                                                    view.reset_conversation(runtime.snapshot().sequence);
                                                    restore_transcript(&mut view,&runtime)?;
                                                    push(&mut view.messages,"已恢复会话，交互授权已重置。".into());
                                                }
                                                Ok(false)=>{},
                                                Err(error)=>view.editor.error=Some(format!("{error:#}")),
                                            }
                                        },
                                        "/tools"=>{view.show_tools= !view.show_tools;view.tools_focused=false;view.editor.clear();},
                                        "/copy"=>{
                                            view.editor.clear();
                                            view.invalidate();
                                            match view.last_answer.clone() {
                                                Some(answer) => {
                                                    use std::io::Write;
                                                    let mut out = io::stdout();
                                                    out.write_all(conversation::osc52(&answer).as_bytes())?;
                                                    out.flush()?;
                                                    push(&mut view.messages, format!("已把最后一条回答（{} 字）发送到剪贴板。终端不支持时（如 macOS 自带终端），按 F6 进入选择模式后用鼠标拖选复制。", answer.chars().count()));
                                                }
                                                None => push(&mut view.messages, "还没有可复制的回答。".into()),
                                            }
                                        },
                                        "/theme"=>{view.light= !view.light;view.editor.clear();},
                                        // Continue from the actual conversation state; never resend the old prompt.
                                        "/retry"=>match runtime.continue_run() {
                                            Ok(_)=>{view.editor.clear();view.scroll=0;},
                                            Err(error)=>view.editor.error=Some(format!("{error:#}")),
                                        },
                                        text if text == "/image" || text.starts_with("/image ") => {
                                            let path = text["/image".len()..].trim();
                                            if path.is_empty() {
                                                view.editor.error = Some(" 用法：/image 图片路径（也可以直接把图片文件拖进终端） ".into());
                                            } else {
                                                let file = mako_sdk::image::pasted_image_paths(path, &snapshot.workspace)
                                                    .and_then(|paths| paths.into_iter().next())
                                                    .unwrap_or_else(|| snapshot.workspace.join(path));
                                                let before = view.editor.images.len();
                                                view.attach(&snapshot, mako_sdk::ImageRef::from_file(&file));
                                                if view.editor.images.len() > before {
                                                    // Keep the attachment; clear only the command text.
                                                    let images = std::mem::take(&mut view.editor.images);
                                                    view.editor.clear();
                                                    view.editor.images = images;
                                                }
                                            }
                                        },
                                        _ if snapshot.status == RuntimeStatus::Running && !view.editor.images.is_empty() => {
                                            view.editor.error = Some(" 图片要在任务结束后随新消息发送（插话只支持文字）；草稿和图片已保留 ".into());
                                        },
                                        text if text.starts_with("/search ")=>{view.search=Some(text[8..].trim().into());view.editor.clear();},
                                        text if text.starts_with('/')=>{
                                            match commands::execute(&runtime,text).await {
                                                Ok(body)=>{if text.starts_with("/goal ")||text.starts_with("/agent ")||text.starts_with("/skill ")||text.starts_with("/compact")||text.starts_with("/plan")||(text.starts_with("/team")&&text.trim()!="/team status")||text.starts_with("/approve")||text.starts_with("/code")||text.starts_with("/init"){view.invalidate();push(&mut view.messages,body);}else{view.popup=Some(body);view.popup_scroll=0;}view.editor.clear();},
                                                Err(error)=>{view.invalidate();push(&mut view.messages,format!("操作未完成：{error:#}"));},
                                            }
                                        },
                                        // While running, Enter steers the active run; if it just ended, start a new one.
                                        _ if snapshot.status == RuntimeStatus::Running => match runtime.steer(snapshot.run_id, prompt.clone()).or_else(|error| if runtime.snapshot().status == RuntimeStatus::Running { Err(error) } else { runtime.submit(prompt.clone()).map(|_| ()) }) {
                                            Ok(()) => view.editor.remember(&prompt),
                                            Err(error) => view.editor.error=Some(format!("{error}；草稿已保留")),
                                        },
                                        _ => match runtime.submit_with_images(if prompt.trim().is_empty() { "请查看附带的图片。".to_owned() } else { prompt.clone() }, view.editor.images.clone()) {
                                            Ok(_) => { view.editor.remember(&prompt);view.scroll=0; },
                                            Err(error) => view.editor.error=Some(format!("{error}；草稿已保留")),
                                        },
                                    }
                                },
                                KeyCode::End if view.editor.is_empty() || key.modifiers.contains(KeyModifiers::CONTROL) => {view.scroll=0;view.tool_scroll=0;},
                                KeyCode::PageUp => view.scroll_by(true,10,view.tools_focused),
                                KeyCode::PageDown => view.scroll_by(false,10,view.tools_focused),
                                _ => {
                                    view.editor.key(key);
                                    // Typing before the suggestion arrived: drop the request.
                                    if view.suggestion_edits.is_some_and(|edits| edits != view.editor.edits) {
                                        view.suggestion_edits = None;
                                        runtime.dismiss_suggestion();
                                    }
                                },
                            }
                        },
                        _ => {},
                    }
                },
            }
        }
        Ok(())
    }.await;
    runtime.shutdown().await;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_runtime::RunResult;
    use ratatui::{Terminal, backend::TestBackend};

    fn buffer_text(terminal: &Terminal<TestBackend>) -> String {
        terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect()
    }

    fn rendered(view: &View) -> String {
        render_conversation(
            &view.messages,
            (&view.thinking, view.thinking_dropped),
            &view.partial,
            120,
            view.expand_tools,
        )
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|s| s.content.as_ref())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
    }

    #[test]
    fn copy_keeps_the_last_answer_on_pause_and_clears_it_for_a_new_session() {
        let mut view = View {
            last_answer: Some("上一条回答".into()),
            details: VecDeque::from(["上次输出".into()]),
            plan_mode: true,
            tool_scroll: 8,
            ..View::default()
        };
        view.event(EventEnvelope {
            sequence: 1,
            run_id: 1,
            event: RuntimeEvent::Completed {
                result: RunResult {
                    text: "轮数上限暂停提示".into(),
                    steps: 100,
                    paused: true,
                    ..RunResult::default()
                },
            },
        });
        assert_eq!(view.last_answer.as_deref(), Some("上一条回答"));
        view.event(EventEnvelope {
            sequence: 2,
            run_id: 1,
            event: RuntimeEvent::SessionReset,
        });
        assert!(view.last_answer.is_none());
        assert!(view.popup.is_none() && view.editor.is_empty());
        view.insert("下一条任务");
        view.event(EventEnvelope {
            sequence: 2,
            run_id: 1,
            event: RuntimeEvent::SessionReset,
        });
        assert_eq!(view.editor.text(), "下一条任务");
        assert_eq!(view.messages.len(), 1);
        assert!(view.details.is_empty() && !view.paused && !view.plan_mode);
        assert_eq!(view.tool_scroll, 0);
    }

    #[test]
    fn tool_calls_fold_to_one_line_and_ctrl_o_expands_them() {
        let mut view = View::default();
        let events = [
            ProgressEvent::ToolStarted {
                call_id: "a".into(),
                name: "read_file".into(),
                arguments: r#"{"path":"src/main.rs"}"#.into(),
            },
            ProgressEvent::ToolFinished {
                call_id: "a".into(),
                name: "read_file".into(),
                result: serde_json::json!({"ok":true,"result":{"content":"FILE_BODY_LINE"}}),
            },
            ProgressEvent::ToolStarted {
                call_id: "b".into(),
                name: "run_command".into(),
                arguments: r#"{"command":"cargo test"}"#.into(),
            },
        ];
        for (sequence, event) in events.into_iter().enumerate() {
            view.event(EventEnvelope {
                sequence: sequence as u64 + 1,
                run_id: 1,
                event: RuntimeEvent::Progress { event },
            });
        }
        assert_eq!(view.messages.len(), 2, "result is attached to its call");
        let folded = rendered(&view);
        assert!(folded.contains("▸ ✓ read_file · src/main.rs"), "{folded}");
        assert!(folded.contains("▸ … run_command · cargo test"), "{folded}");
        assert!(!folded.contains("FILE_BODY_LINE"));
        view.expand_tools = true;
        let expanded = rendered(&view);
        assert!(expanded.contains("▾ ✓ read_file") && expanded.contains("FILE_BODY_LINE"));
    }

    #[test]
    fn reasoning_streams_live_then_folds_before_the_answer() {
        let mut view = View::default();
        let mut sequence = 0;
        let mut send = |view: &mut View, event| {
            sequence += 1;
            view.event(EventEnvelope {
                sequence,
                run_id: 1,
                event: RuntimeEvent::Progress { event },
            });
        };
        send(
            &mut view,
            ProgressEvent::ReasoningDelta {
                text: "先读 README\n".into(),
            },
        );
        // Qwen sends empty answer fragments between reasoning chunks.
        send(
            &mut view,
            ProgressEvent::ModelTextDelta {
                text: String::new(),
            },
        );
        send(
            &mut view,
            ProgressEvent::ModelTextDelta { text: "\n".into() },
        );
        send(
            &mut view,
            ProgressEvent::ReasoningDelta {
                text: "再看测试".into(),
            },
        );
        assert!(
            view.messages.is_empty(),
            "empty fragments must not fold the reasoning"
        );
        assert_eq!(view.thinking, "先读 README\n再看测试");
        let live = rendered(&view);
        assert!(
            live.contains("思考中") && live.contains("再看测试"),
            "{live}"
        );
        send(
            &mut view,
            ProgressEvent::ModelTextDelta {
                text: "答案".into(),
            },
        );
        assert!(view.thinking.is_empty());
        assert!(
            matches!(view.messages.back(), Some(Entry::Thinking(t, _)) if t.contains("先读 README"))
        );
        let folded = rendered(&view);
        assert!(
            folded.contains("▸ 思考") && !folded.contains("再看测试") && folded.contains("答案")
        );
    }

    fn progress(view: &mut View, event: ProgressEvent) {
        let sequence = view.last_sequence + 1;
        view.event(EventEnvelope {
            sequence,
            run_id: 1,
            event: RuntimeEvent::Progress { event },
        });
    }

    /// M-03: reasoning past the keep limit keeps the newest text (the live tail
    /// keeps moving) and counts what was dropped.
    #[test]
    fn long_reasoning_keeps_the_newest_text_and_counts_the_rest() {
        let mut view = View::default();
        for i in 0..100 {
            progress(
                &mut view,
                ProgressEvent::ReasoningDelta {
                    text: format!("第{i:03}段{}\n", "推".repeat(995)),
                },
            );
        }
        progress(
            &mut view,
            ProgressEvent::ReasoningDelta {
                text: "最后一句".into(),
            },
        );
        let total = view.thinking_chars + view.thinking_dropped;
        assert_eq!(total, 100 * 1001 + 4);
        assert!(view.thinking_chars <= conversation::THINKING_KEEP_CHARS + 8_000);
        assert_eq!(view.thinking.chars().count(), view.thinking_chars);
        let live = rendered(&view);
        assert!(
            live.contains("100.1k 字") && live.contains("思考预览已达上限"),
            "{live}"
        );
        assert!(
            live.contains("最后一句"),
            "the newest reasoning is still shown"
        );
        assert!(
            !view.thinking.contains("第000段"),
            "the oldest text was dropped"
        );
        progress(
            &mut view,
            ProgressEvent::ModelTextDelta {
                text: "答案".into(),
            },
        );
        assert!(matches!(view.messages.back(), Some(Entry::Thinking(_, dropped)) if *dropped > 0));
        assert_eq!((view.thinking_chars, view.thinking_dropped), (0, 0));
    }

    /// M-01: an automatic retry folds the broken reply and says that nothing ran.
    #[test]
    fn model_retry_sets_the_broken_reply_aside() {
        let mut view = View::default();
        progress(
            &mut view,
            ProgressEvent::ReasoningDelta {
                text: "想到一半".into(),
            },
        );
        progress(
            &mut view,
            ProgressEvent::ModelTextDelta {
                text: "半句".into(),
            },
        );
        progress(
            &mut view,
            ProgressEvent::ModelRetry {
                attempt: 1,
                max_attempts: 2,
                delay_secs: 1,
                error: "读取模型流失败: connection abort (os error 53)".into(),
            },
        );
        assert!(view.thinking.is_empty() && view.partial.is_empty());
        let text = rendered(&view);
        assert!(text.contains("已作废") && text.contains("半句"), "{text}");
        assert!(
            text.contains("第 1/2 次") && text.contains("不会重复操作"),
            "{text}"
        );
        progress(
            &mut view,
            ProgressEvent::ReasoningDelta {
                text: "重新想".into(),
            },
        );
        assert_eq!(view.thinking, "重新想");
    }

    /// M-01: a failed goal run shows one message whose hint resumes the goal.
    #[test]
    fn failed_goal_run_points_to_goal_resume_once() {
        let mut view = View {
            goal_note: Some("**目标已暂停**（1 轮）\n\n运行出错，已暂停：读取模型流失败: x。处理后输入 /goal resume 继续".into()),
            ..View::default()
        };
        view.event(EventEnvelope {
            sequence: 1,
            run_id: 1,
            event: RuntimeEvent::Failed {
                error: "读取模型流失败: x".into(),
            },
        });
        let text = rendered(&view);
        assert_eq!(text.matches("读取模型流失败").count(), 1, "{text}");
        assert!(text.contains("/goal resume（或 /retry）继续目标"), "{text}");
        assert!(
            failure_hint("读取模型流失败: error decoding response body", false)
                .contains("连接中断")
        );
    }

    /// M-03: the activity line says when the model has gone quiet, but not
    /// while a tool runs.
    #[test]
    fn activity_line_reports_model_silence() {
        let snapshot = RuntimeSnapshot::default();
        let text = |line: Line| {
            line.spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        let quiet = text(activity_line(
            &snapshot,
            Duration::from_secs(147),
            true,
            Duration::from_secs(40),
        ));
        assert!(
            quiet.contains("正在思考 · 147s · 40s 未收到模型数据"),
            "{quiet}"
        );
        let busy = text(activity_line(
            &snapshot,
            Duration::from_secs(147),
            true,
            Duration::from_secs(2),
        ));
        assert!(!busy.contains("未收到"), "{busy}");
        let tool = RuntimeSnapshot {
            phase: "执行工具 run_command".into(),
            ..RuntimeSnapshot::default()
        };
        assert!(
            !text(activity_line(
                &tool,
                Duration::from_secs(90),
                false,
                Duration::from_secs(90)
            ))
            .contains("未收到")
        );
    }

    /// M-02: when the live block below shrinks, the lines being read stay put.
    #[test]
    fn scrolled_view_stays_in_place_when_content_below_shrinks() {
        let mut view = View {
            scroll: 10,
            rendered: Some((80, vec![Line::raw(""); 100])),
            ..View::default()
        };
        view.invalidate();
        assert_eq!(view.anchor, Some((80, 100)));
        // Simulate the next render with 97 lines (as draw() does).
        let (old_width, old_length) = view.anchor.take().unwrap();
        let new_length = 97usize;
        assert_eq!(old_width, 80);
        view.scroll = (view.scroll + new_length).saturating_sub(old_length).max(1);
        assert_eq!(view.scroll, 7);
    }

    #[test]
    fn failure_hint_matches_the_cause() {
        assert!(failure_hint("模型 API HTTP 401: invalid key", false).contains("F3"));
        assert!(failure_hint("模型 API HTTP 429: slow down", false).contains("限流"));
        assert!(failure_hint("模型连接失败: operation timed out", false).contains("/retry"));
        assert!(!failure_hint("模型连接失败: operation timed out", false).contains("F3"));
        assert!(!failure_hint("provider 返回了非 assistant 消息", false).contains("F3"));
    }

    #[test]
    fn only_read_only_commands_run_during_a_task() {
        for ok in [
            "/help",
            "/status",
            "/context",
            "/tools",
            "/search foo",
            "/permissions",
        ] {
            assert!(commands::allowed_while_running(ok), "{ok}");
        }
        for blocked in [
            "/plan",
            "/compact",
            "/init",
            "/skill x y",
            "/permissions reset",
            "/new",
        ] {
            assert!(!commands::allowed_while_running(blocked), "{blocked}");
        }
    }

    #[test]
    fn cancel_keeps_streamed_text_and_pause_enables_continue() {
        let mut view = View::default();
        let mut sequence = 0;
        let mut send = |view: &mut View, event| {
            sequence += 1;
            view.event(EventEnvelope {
                sequence,
                run_id: 1,
                event,
            });
        };
        send(
            &mut view,
            RuntimeEvent::Progress {
                event: ProgressEvent::ModelTextDelta {
                    text: "半截回答".into(),
                },
            },
        );
        send(&mut view, RuntimeEvent::Cancelled);
        assert!(
            view.messages
                .iter()
                .any(|m| m.contains("已中断") && m.contains("半截回答"))
        );
        send(
            &mut view,
            RuntimeEvent::Completed {
                result: RunResult {
                    text: "暂停".into(),
                    steps: 100,
                    paused: true,
                    ..RunResult::default()
                },
            },
        );
        assert!(view.paused);
        send(
            &mut view,
            RuntimeEvent::Started {
                prompt: "继续上一任务".into(),
            },
        );
        assert!(!view.paused);
    }

    #[test]
    fn unclosed_tool_or_user_fence_does_not_corrupt_following_message() {
        let messages = VecDeque::from([
            Entry::from("```text\ntruncated output\n[F5 details]".to_owned()),
            Entry::from("**DONE_BOLD**".to_owned()),
        ]);
        let lines = render_conversation(&messages, ("", 0), "", 100, false);
        assert!(lines.iter().flat_map(|l| l.spans.iter()).any(|s| {
            s.content.contains("DONE_BOLD")
                && s.style
                    .add_modifier
                    .contains(ratatui::style::Modifier::BOLD)
        }));
    }

    #[test]
    fn markdown_keeps_styles_and_code_but_removes_fence_markers() {
        use ratatui::style::Modifier;
        let text = markdown(
            "# Heading\n\n**bold** and `inline`\n\n- item\n\n```html\n<section>Hello</section>\n```\n",
        );
        let lines = wrap_styled(text, 80);
        let visible = lines
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>();
        assert!(visible.contains("Heading") && visible.contains("<section>Hello</section>"));
        assert!(!visible.contains("```"));
        assert!(!visible.contains("**bold**"));
        assert!(
            lines.iter().flat_map(|l| l.spans.iter()).any(
                |s| s.content.contains("bold") && s.style.add_modifier.contains(Modifier::BOLD)
            )
        );
    }

    #[test]
    fn scrolling_is_bounded_and_preserves_reading_position_on_new_answer() {
        let mut view = View::default();
        let content = (0..70)
            .map(|i| format!("line-{i:03}\n"))
            .collect::<String>();
        push(&mut view.messages, content);
        let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        let bottom = buffer_text(&terminal);
        assert!(bottom.contains("line-069"));
        view.scroll_by(true, 20, false);
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        let before = buffer_text(&terminal);
        assert!(!before.contains("line-069"));
        let offset = view.scroll;
        view.event(EventEnvelope {
            sequence: 1,
            run_id: 1,
            event: RuntimeEvent::Completed {
                result: RunResult {
                    text: "new answer".into(),
                    steps: 1,
                    usage: vec![],
                    paused: false,
                    goal: None,
                },
            },
        });
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        assert!(view.scroll > offset);
        // The body remains at the same old lines while the footer/status can change.
        let after = buffer_text(&terminal);
        for i in 40..45 {
            if before.contains(&format!("line-{i:03}")) {
                assert!(after.contains(&format!("line-{i:03}")));
            }
        }
        view.scroll_by(true, usize::MAX, false);
        assert_eq!(view.scroll, view.scroll_max);
        view.scroll_by(false, usize::MAX, false);
        assert_eq!(view.scroll, 0);
        terminal
            .draw(|f| view.draw(f, "fixture", &RuntimeSnapshot::default()))
            .unwrap();
        assert!(buffer_text(&terminal).contains("new answer"));
    }

    #[test]
    fn ignores_old_events_after_snapshot_recovery() {
        let mut view = View {
            last_sequence: 100,
            ..View::default()
        };
        view.event(EventEnvelope {
            sequence: 99,
            run_id: 1,
            event: RuntimeEvent::Started {
                prompt: "旧消息".into(),
            },
        });
        assert!(view.messages.is_empty());
        view.event(EventEnvelope {
            sequence: 101,
            run_id: 2,
            event: RuntimeEvent::Started {
                prompt: "新消息".into(),
            },
        });
        assert_eq!(view.messages.len(), 1);
        assert!(view.messages[0].contains("新消息"));
    }

    #[test]
    fn busy_indicator_animates_without_model_events_and_disappears_when_stopped() {
        let mut view = View::default();
        push(&mut view.messages, "line\n".repeat(70));
        let mut snapshot = RuntimeSnapshot {
            status: RuntimeStatus::Running,
            phase: "等待模型".into(),
            ..Default::default()
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 25)).unwrap();
        view.started = Some(std::time::Instant::now());
        terminal
            .draw(|f| view.draw(f, "fixture", &snapshot))
            .unwrap();
        let first = buffer_text(&terminal);
        assert!(first.replace(' ', "").contains("正在生成回复或文件内容"));
        view.scroll_by(true, 10, false);
        let scroll = view.scroll;
        terminal
            .draw(|f| view.draw(f, "fixture", &snapshot))
            .unwrap();
        let reading = buffer_text(&terminal);
        view.started = Some(std::time::Instant::now() - Duration::from_millis(250));
        terminal
            .draw(|f| view.draw(f, "fixture", &snapshot))
            .unwrap();
        assert_ne!(reading, buffer_text(&terminal));
        assert_eq!(view.scroll, scroll);
        assert_eq!(view.messages.len(), 1);
        for status in [
            RuntimeStatus::Completed,
            RuntimeStatus::Failed,
            RuntimeStatus::Cancelled,
            RuntimeStatus::Idle,
            RuntimeStatus::Closed,
        ] {
            snapshot.status = status;
            terminal
                .draw(|f| view.draw(f, "fixture", &snapshot))
                .unwrap();
            assert!(!buffer_text(&terminal).contains("Ctrl+C"));
        }
        snapshot.status = RuntimeStatus::Running;
        for (width, height) in [(20, 8), (2, 2)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|f| view.draw(f, "fixture", &snapshot))
                .unwrap();
        }
    }

    #[test]
    fn renders_runtime_results_and_tool_activity_in_small_and_normal_terminals() {
        let mut view = View::default();
        view.event(EventEnvelope {
            sequence: 1,
            run_id: 1,
            event: RuntimeEvent::Started {
                prompt: "修复测试".into(),
            },
        });
        view.event(EventEnvelope {
            sequence: 2,
            run_id: 1,
            event: RuntimeEvent::Progress {
                event: ProgressEvent::ToolStarted {
                    arguments: "{}".into(),
                    call_id: "1".into(),
                    name: "read_file".into(),
                },
            },
        });
        view.event(EventEnvelope {
            sequence: 3,
            run_id: 1,
            event: RuntimeEvent::Completed {
                result: RunResult {
                    text: "修复完成".into(),
                    steps: 2,
                    usage: vec![],
                    paused: false,
                    goal: None,
                },
            },
        });
        for (width, height) in [(100, 25), (20, 8), (2, 2)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| view.draw(frame, "qwen/qwen4-max", &RuntimeSnapshot::default()))
                .unwrap();
            if width == 100 {
                let buffer = terminal.backend().buffer();
                let rendered: String = buffer.content().iter().map(|cell| cell.symbol()).collect();
                assert!(rendered.contains("read_file"));
                // Wide glyphs occupy a symbol cell plus a blank continuation cell.
                assert!(rendered.replace(' ', "").contains("修复完成"));
            }
        }
    }
}

#[cfg(test)]
mod context_tests {
    use super::*;

    #[test]
    fn context_indicator_stays_visible_with_long_workspace_paths() {
        use ratatui::{Terminal, backend::TestBackend};
        for root in [
            "/very/long/workspace".repeat(10),
            "/项目/很长的工作区".repeat(10),
        ] {
            for width in [80, 130] {
                let snapshot = RuntimeSnapshot {
                    workspace: root.clone().into(),
                    approvals_enabled: true,
                    phase: "完成".into(),
                    context: Some(std::sync::Arc::new(mako_runtime::ContextUsage {
                        estimated_tokens: 7000,
                        max_tokens: 10_000,
                        compact_at: 8000,
                        ..Default::default()
                    })),
                    ..Default::default()
                };
                let mut terminal = Terminal::new(TestBackend::new(width, 32)).unwrap();
                terminal
                    .draw(|frame| View::default().draw(frame, "fixture", &snapshot))
                    .unwrap();
                let buffer = terminal.backend().buffer();
                let row: String = (0..width).map(|x| buffer[(x, 2)].symbol()).collect();
                let compact = row.replace(' ', "");
                assert!(compact.contains("上下文70%·7k/10k"), "{row}");
                assert!(compact.contains("写入:询问命令:询问"), "{row}");
                assert!(row.contains('…'), "{row}");
            }
        }
    }

    #[test]
    fn cache_label_shows_last_request_only_when_reported() {
        let mut cache = mako_runtime::CacheStats::default();
        assert_eq!(cache_label(&cache), None);
        cache.last = Some(mako_sdk::PromptCache {
            prompt_tokens: 1200,
            cached_tokens: 1024,
            cache_write_tokens: 0,
        });
        assert_eq!(cache_label(&cache).as_deref(), Some("缓存 85%"));
    }

    #[test]
    fn context_popup_reports_cache_hits() {
        let last = mako_sdk::PromptCache {
            prompt_tokens: 2000,
            cached_tokens: 1500,
            cache_write_tokens: 400,
        };
        let cache = mako_runtime::CacheStats {
            last: Some(last),
            requests: 2,
            prompt_tokens: 3000,
            cached_tokens: 1500,
            cache_write_tokens: 400,
        };
        let text = commands::cache_text(&cache);
        assert!(
            text.contains("上次请求　命中 1500 / 2000 token（75%），新写入缓存 400"),
            "{text}"
        );
        assert!(
            text.contains("本会话累计　命中 1500 / 3000 token（50%），2 次请求"),
            "{text}"
        );
        let text = commands::cache_text(&mako_runtime::CacheStats {
            last: None,
            ..cache
        });
        assert!(text.contains("上次请求　厂商未报告缓存字段"), "{text}");
    }

    #[test]
    fn context_label_rounds_and_warns() {
        let usage = |estimated| mako_runtime::ContextUsage {
            estimated_tokens: estimated,
            max_tokens: 128_000,
            compact_at: 102_400,
            ..Default::default()
        };
        assert_eq!(
            context_label(&usage(29_400)),
            ("上下文 22% · 29k/128k".into(), Color::Cyan)
        );
        assert_eq!(context_label(&usage(80_000)).1, Color::Yellow);
        assert_eq!(context_label(&usage(102_400)).1, Color::Red);
        assert_eq!(context_label(&usage(900)).0, "上下文 0% · 900/128k");
    }

    #[test]
    fn context_popup_lists_largest_results() {
        let text = commands::context_text(&mako_runtime::ContextUsage {
            estimated_tokens: 50_000,
            max_tokens: 100_000,
            compact_at: 80_000,
            largest_tool_results: vec![mako_runtime::ToolResultSize {
                name: "read_file".into(),
                summary: "Cargo.lock".into(),
                tokens: 30_000,
            }],
            ..Default::default()
        });
        assert!(text.contains("50%") && text.contains("还差约 30000"));
        assert!(text.contains("30000　read_file　Cargo.lock"));
        assert!(text.contains("厂商尚未报告缓存命中"));
        assert!(text.contains("估算"));
    }
}
