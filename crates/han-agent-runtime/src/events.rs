use crate::agent::RunResult;
use crate::{ApprovalDecision, ApprovalRequest};
use han_agent_sdk::Permissions;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProgressEvent {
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
        call_id: String,
        name: String,
    },
    ToolFinished {
        call_id: String,
        name: String,
        result: Value,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuntimeEvent {
    ModelChanged { provider: String, model: String },
    Started { prompt: String },
    Progress { event: ProgressEvent },
    Completed { result: RunResult },
    Failed { error: String },
    Cancelled,
    Closed,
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
    pub approvals_enabled: bool,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub pending_approval: Option<Arc<ApprovalRequest>>,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub model: String,
    pub status: RuntimeStatus,
    pub run_id: u64,
    pub sequence: u64,
    pub last_result: Option<RunResult>,
    pub last_error: Option<String>,
}

impl Default for RuntimeSnapshot {
    fn default() -> Self {
        Self {
            approvals_enabled: false,
            permissions: Permissions::default(),
            pending_approval: None,
            provider: String::new(),
            model: String::new(),
            status: RuntimeStatus::Idle,
            run_id: 0,
            sequence: 0,
            last_result: None,
            last_error: None,
        }
    }
}

/// Serializable boundary for a future IPC/HTTP/Tauri adapter.
/// This is a contract, not a network server or an authentication boundary.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RuntimeCommand {
    Approve {
        run_id: u64,
        approval_id: u64,
        decision: ApprovalDecision,
    },
    Submit {
        prompt: String,
    },
    Cancel {
        run_id: u64,
    },
    Snapshot,
    Shutdown,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuntimeReply {
    ApprovalSubmitted { accepted: bool },
    Started { run_id: u64 },
    CancellationRequested { accepted: bool },
    Snapshot { snapshot: RuntimeSnapshot },
    Stopped,
}
