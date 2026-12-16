use crate::agent::RunResult;
use crate::{ApprovalDecision, ApprovalRequest};
use mako_sdk::Permissions;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProgressEvent {
    ModelTextDelta {
        text: String,
    },
    /// The model's visible reasoning, streamed before its answer or tool calls.
    ReasoningDelta {
        text: String,
    },
    /// The model connection broke before the reply was complete (see
    /// `mako_sdk::StreamInterrupted`). Nothing from the broken reply was
    /// executed; the same request is sent again after `delay_secs`. Hosts should
    /// set aside the partial reasoning/answer shown so far.
    ModelRetry {
        attempt: u32,
        max_attempts: u32,
        delay_secs: u64,
        error: String,
    },
    /// A lifecycle hook reported something for the user: `systemMessage`,
    /// a failure that was ignored, or why the agent continues. See docs/hooks.
    HookNotice {
        event: String,
        message: String,
    },
    SubagentStarted {
        name: String,
    },
    SubagentFinished {
        name: String,
        success: bool,
    },
    ApprovalRequested {
        request: Arc<ApprovalRequest>,
    },
    ApprovalResolved {
        approval_id: u64,
        decision: Option<ApprovalDecision>,
    },
    StepStarted {
        step: usize,
    },
    ToolStarted {
        #[serde(default)]
        arguments: String,
        call_id: String,
        name: String,
    },
    ToolFinished {
        call_id: String,
        name: String,
        result: Value,
    },
    /// The conversation sent to the model was compacted (automatically or via /compact).
    ContextCompacted {
        report: crate::agent::CompactionReport,
    },
    /// The agent replaced its todo list (full list, not a diff).
    TodosUpdated {
        todos: Vec<crate::session::Todo>,
    },
    PlanModeChanged {
        enabled: bool,
    },
    /// Code Mode (`execute_code`) was switched on or off.
    CodeModeChanged {
        enabled: bool,
    },
    /// Plan mode produced a plan; the turn has ended and waits for /approve.
    PlanProposed {
        plan: String,
    },
    /// Context size after a model response or compaction.
    ContextUsage {
        usage: crate::agent::ContextUsage,
    },
    /// A message sent during the run was queued for the next step.
    SteeringQueued {
        text: String,
    },
    /// A queued message was added to the conversation.
    SteeringDelivered {
        text: String,
    },
    /// The run ended before these queued messages could be delivered.
    SteeringDropped {
        texts: Vec<String>,
    },
    /// Team mode was turned on or off (`/team`, `--team`); see docs/agent-team.
    TeamModeChanged {
        enabled: bool,
    },
    /// Full team state after any change (members, statuses, task list).
    TeamUpdated {
        team: crate::agent::TeamSnapshot,
    },
    /// A message between team members, including teammate reports to the lead.
    TeamMessage {
        from: String,
        to: String,
        text: String,
    },
    /// A teammate started a tool or a tool failed.
    TeammateActivity {
        name: String,
        text: String,
    },
    /// The goal changed: a turn started, its status changed, or it was cleared.
    GoalUpdated {
        goal: Option<crate::session::Goal>,
    },
    /// A goal turn ended and the goal continues; `text` is that turn's answer
    /// (hosts that did not receive it streamed can show it now).
    GoalTurnFinished {
        turn: u32,
        text: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuntimeEvent {
    Notice {
        message: String,
    },
    SessionReset,
    ModelChanged {
        provider: String,
        model: String,
    },
    Started {
        prompt: String,
    },
    Progress {
        event: ProgressEvent,
    },
    Completed {
        result: RunResult,
    },
    Failed {
        error: String,
    },
    Cancelled,
    Closed,
    /// A next-prompt suggestion for the run that just completed, shown as
    /// grey text in the input box (see docs/prompt-suggestion). `usage` is the
    /// suggestion request's own usage object.
    PromptSuggestion {
        text: String,
        usage: Value,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EventEnvelope {
    pub sequence: u64,
    pub run_id: u64,
    pub event: RuntimeEvent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeStatus {
    Idle,
    Running,
    Completed,
    Failed,
    Cancelled,
    Closed,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuntimeSnapshot {
    #[serde(default)]
    pub session_path: Option<std::path::PathBuf>,
    #[serde(default)]
    pub credential_source: String,
    #[serde(default)]
    pub endpoint: String,
    #[serde(default)]
    pub notice: Option<String>,
    #[serde(default)]
    pub workspace: std::path::PathBuf,
    #[serde(default)]
    pub phase: String,
    #[serde(default)]
    pub approvals_enabled: bool,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub pending_approval: Option<Arc<ApprovalRequest>>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    /// The current model accepts image attachments.
    #[serde(default)]
    pub supports_images: bool,
    /// Code Mode (`execute_code`) is on.
    #[serde(default)]
    pub code_mode: bool,
    pub status: RuntimeStatus,
    pub run_id: u64,
    pub sequence: u64,
    pub last_result: Option<RunResult>,
    pub last_error: Option<String>,
    /// Latest context usage; refreshed after each model response and when idle.
    #[serde(default)]
    pub context: Option<Arc<crate::agent::ContextUsage>>,
    /// Team mode is on (`/team`, `--team`).
    #[serde(default)]
    pub team_mode: bool,
    /// Latest team state while team mode is on.
    #[serde(default)]
    pub team: Option<Arc<crate::agent::TeamSnapshot>>,
    /// The current goal, if any (see docs/goal-mode).
    #[serde(default)]
    pub goal: Option<Arc<crate::session::Goal>>,
    /// Next-prompt suggestions are on (`/suggest`, see docs/prompt-suggestion).
    #[serde(default)]
    pub prompt_suggestions: bool,
}

impl Default for RuntimeSnapshot {
    fn default() -> Self {
        Self {
            session_path: None,
            credential_source: String::new(),
            endpoint: String::new(),
            notice: None,
            workspace: Default::default(),
            phase: String::new(),
            approvals_enabled: false,
            permissions: Permissions::default(),
            pending_approval: None,
            provider: String::new(),
            supports_images: false,
            code_mode: false,
            model: String::new(),
            status: RuntimeStatus::Idle,
            run_id: 0,
            sequence: 0,
            last_result: None,
            last_error: None,
            context: None,
            team_mode: false,
            team: None,
            goal: None,
            prompt_suggestions: false,
        }
    }
}

/// Serializable boundary for a future IPC/HTTP/Tauri adapter.
/// This is a contract, not a network server or an authentication boundary.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeCommand {
    History,
    Project,
    ReloadProject,
    RevokePermissions,
    NewSession,
    Approve {
        run_id: u64,
        approval_id: u64,
        decision: ApprovalDecision,
    },
    Submit {
        prompt: String,
        /// Image files sent with the message (absolute or workspace-relative).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<std::path::PathBuf>,
    },
    /// Continue the previous task from the current state without a new user message.
    Continue,
    /// Add a message to the active run; delivered at the next step boundary.
    Steer {
        run_id: u64,
        prompt: String,
    },
    Cancel {
        run_id: u64,
    },
    Snapshot,
    /// Context usage breakdown (`/context`).
    Context,
    /// Set, inspect, pause, resume or clear the goal (`/goal`).
    Goal {
        action: crate::agent::GoalAction,
    },
    Shutdown,
}

// One reply per command; a boxed snapshot would only complicate the public API.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuntimeReply {
    History { messages: Vec<TranscriptEntry> },
    Project { context: mako_sdk::ProjectContext },
    Updated,
    ApprovalSubmitted { accepted: bool },
    Started { run_id: u64 },
    SteeringQueued,
    CancellationRequested { accepted: bool },
    Snapshot { snapshot: RuntimeSnapshot },
    Context { usage: crate::agent::ContextUsage },
    Goal { goal: Option<crate::session::Goal> },
    Stopped,
}

/// Portable UI history; excludes system instructions and provider reasoning fields.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub role: String,
    pub content: String,
}
