//! Where the agent loop calls lifecycle hooks and what their outcomes mean.
//! Matching, running and folding results live in `mako_sdk::hooks`.
//! Design: docs/hooks/04-engineering/technical-design.md
use super::{Agent, Cancelled, RunResult};
use crate::events::ProgressEvent;
use anyhow::Result;
use mako_sdk::hooks::{HookEvent, HookOutcome};
use serde_json::{Value, json};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// Times one run may be kept going by Stop hooks; protects against a hook
/// that blocks forever (the step limit applies as well).
pub(crate) const MAX_STOP_BLOCKS: usize = 5;

/// What the prompt hooks decided about a user message.
pub(crate) enum PromptDecision {
    /// Send it, with optional extra context for the model.
    Proceed(Option<String>),
    /// Do not send it; the reply shown to the user instead.
    Blocked(RunResult),
}

impl Agent {
    /// Hooks are configured by the host (`build_agent`); the default is none.
    pub fn set_hooks(&mut self, hooks: Arc<mako_sdk::Hooks>) {
        self.hooks = hooks;
    }

    pub(crate) fn hooks(&self) -> Arc<mako_sdk::Hooks> {
        self.hooks.clone()
    }

    /// Stable id of this conversation for hook scripts: the session file name
    /// when there is one, otherwise an id made when the conversation started.
    fn hook_session_id(&self) -> String {
        self.session_path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.hook_session_id.clone())
    }

    /// Fields every event carries, plus the event's own `fields`.
    fn hook_input(&self, fields: Value) -> Value {
        let mut input = json!({
            "session_id": self.hook_session_id(),
            "transcript_path": self.session_path.as_ref().map(|p| p.display().to_string()),
            "cwd": self.tools.root().display().to_string(),
            "permission_mode": if self.plan_mode { "plan" } else { "default" },
        });
        if let Some(actor) = &self.actor {
            input["agent_type"] = json!(actor);
        }
        if let (Some(object), Value::Object(extra)) = (input.as_object_mut(), fields) {
            object.extend(extra);
        }
        input
    }

    /// Run the hooks of one event; `None` when the run was cancelled meanwhile
    /// (the hook processes are killed). Notices go to the user right away.
    pub(crate) async fn run_hooks(
        &self,
        event: HookEvent,
        target: Option<&str>,
        fields: Value,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Option<HookOutcome> {
        if !self.hooks.listens(event) {
            return Some(HookOutcome::default());
        }
        let input = self.hook_input(fields);
        let outcome = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return None,
            outcome = self.hooks.run(event, target, input) => outcome,
        };
        for message in &outcome.notices {
            emit(ProgressEvent::HookNotice {
                event: event.name().into(),
                message: message.clone(),
            });
        }
        Some(outcome)
    }

    /// `continue: false` from a tool hook: end the run after the current batch.
    pub(crate) fn request_halt(&self, reason: String) {
        self.hook_halt.lock().unwrap().get_or_insert(reason);
    }

    pub(crate) fn take_halt(&self) -> Option<String> {
        self.hook_halt.lock().unwrap().take()
    }

    /// SessionStart (first prompt of a conversation) and UserPromptSubmit,
    /// before the user message is added. Main agent only.
    pub(crate) async fn prompt_hooks(
        &mut self,
        prompt: &str,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Result<PromptDecision> {
        if self.depth > 0 {
            return Ok(PromptDecision::Proceed(None));
        }
        let mut context = Vec::new();
        if let Some(source) = self.session_start_source.take() {
            let outcome = self
                .run_hooks(
                    HookEvent::SessionStart,
                    Some(source),
                    json!({"source": source}),
                    cancellation,
                    emit,
                )
                .await
                .ok_or(Cancelled)?;
            context.extend(outcome.context);
        }
        let outcome = self
            .run_hooks(
                HookEvent::UserPromptSubmit,
                None,
                json!({"prompt": prompt}),
                cancellation,
                emit,
            )
            .await
            .ok_or(Cancelled)?;
        if let Some(reason) = outcome.block.or(outcome.halt) {
            return Ok(PromptDecision::Blocked(RunResult {
                text: format!("这条消息被 UserPromptSubmit hook 拦截，没有发送给模型：\n{reason}"),
                ..RunResult::default()
            }));
        }
        context.extend(outcome.context);
        Ok(PromptDecision::Proceed(
            (!context.is_empty()).then(|| context.join("\n\n")),
        ))
    }

    /// Stop / SubagentStop. `Some(reason)`: a hook wants the agent to keep
    /// working; the reason is sent to the model as the next user message.
    pub(crate) async fn stop_hooks(
        &self,
        answer: &str,
        stop_hook_active: bool,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Result<Option<String>> {
        let event = if self.depth == 0 {
            HookEvent::Stop
        } else {
            HookEvent::SubagentStop
        };
        let outcome = self
            .run_hooks(
                event,
                None,
                json!({"stop_hook_active": stop_hook_active, "last_assistant_message": answer}),
                cancellation,
                emit,
            )
            .await
            .ok_or(Cancelled)?;
        // `continue: false` wins over a block: the hook asked to end.
        if outcome.halt.is_some() {
            return Ok(None);
        }
        Ok(outcome.block)
    }

    /// PreCompact: informs scripts (e.g. back up the transcript); cannot block,
    /// since automatic compaction is what keeps the next request within limits.
    pub(crate) async fn pre_compact_hooks(
        &self,
        manual: bool,
        focus: Option<&str>,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
    ) -> Result<()> {
        let trigger = if manual { "manual" } else { "auto" };
        self.run_hooks(
            HookEvent::PreCompact,
            Some(trigger),
            json!({"trigger": trigger, "custom_instructions": focus.unwrap_or_default()}),
            cancellation,
            emit,
        )
        .await
        .ok_or(Cancelled)?;
        Ok(())
    }
}

/// Tool arguments as JSON for `tool_input`; malformed arguments stay a string.
pub(crate) fn tool_input(arguments: &str) -> Value {
    serde_json::from_str(arguments).unwrap_or_else(|_| json!(arguments))
}

/// The user message after prompt hooks added context.
pub(crate) fn with_context(prompt: &str, context: Option<String>) -> String {
    match context {
        Some(context) => format!("{prompt}\n\n<hook_context>\n{context}\n</hook_context>"),
        None => prompt.to_owned(),
    }
}

/// Model-visible message after a Stop hook refused to let the agent stop.
pub(crate) fn stop_feedback(event: HookEvent, reason: &str) -> String {
    format!(
        "<hook_feedback event=\"{event}\">\n{reason}\n</hook_feedback>\n上面是用户配置的 {event} hook 的反馈：任务还不能结束。请据此继续完成，不要只复述反馈。"
    )
}
