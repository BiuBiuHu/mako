//! In-memory capability approvals shared by all frontends of a runtime.
use crate::ProgressEvent;
use mako_sdk::{PermissionKind, Permissions, provider::ToolCall};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::{
    collections::HashSet,
    sync::{Arc, Mutex},
};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    AllowOnce,
    AllowSession,
    Deny,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub approval_id: u64,
    pub run_id: u64,
    pub call_id: String,
    #[serde(default)]
    pub actor: Option<String>,
    pub workspace: PathBuf,
    pub tool_name: String,
    pub permission: PermissionKind,
    /// Exact arguments passed to the tool, never a model-authored summary.
    pub arguments: String,
    /// Local preview only. Do not serialize file contents into host events.
    #[serde(skip)]
    pub previous_content: Option<Arc<str>>,
}

struct Pending {
    request: Arc<ApprovalRequest>,
    reply: oneshot::Sender<ApprovalDecision>,
}
struct State {
    run_id: u64,
    next_id: u64,
    permissions: Permissions,
    startup: Permissions,
    undo: std::collections::VecDeque<mako_sdk::tools::FileChange>,
    pending: Option<Pending>,
    denied: HashSet<(String, String)>,
}

#[derive(Clone)]
pub(crate) struct Approvals {
    state: Arc<Mutex<State>>,
    /// Teammates ask concurrently; the host shows one approval at a time.
    gate: Arc<tokio::sync::Mutex<()>>,
}
impl Approvals {
    pub fn new(permissions: Permissions) -> Self {
        Self {
            gate: Default::default(),
            state: Arc::new(Mutex::new(State {
                run_id: 0,
                next_id: 0,
                permissions,
                startup: permissions,
                undo: Default::default(),
                pending: None,
                denied: HashSet::new(),
            })),
        }
    }
    pub fn start_run(&self, run_id: u64) {
        let mut state = self.state.lock().unwrap();
        state.run_id = run_id;
        state.denied.clear();
        state.pending = None;
    }
    pub fn revoke(&self) {
        let mut state = self.state.lock().unwrap();
        state.permissions = Permissions::default();
        // A manual revocation must survive session changes.
        state.startup = Permissions::default();
    }
    pub fn reset_session(&self) {
        let mut state = self.state.lock().unwrap();
        state.undo.clear();
        state.permissions = state.startup;
        state.denied.clear();
    }
    pub fn record(&self, change: mako_sdk::tools::FileChange) {
        if !change.changed() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        if state.undo.len() >= 10 {
            state.undo.pop_front();
        }
        state.undo.push_back(change);
    }
    pub fn undo(&self, confirm: bool) -> anyhow::Result<String> {
        let mut state = self.state.lock().unwrap();
        let change = state
            .undo
            .back()
            .ok_or_else(|| anyhow::anyhow!("本会话没有可撤销的文件操作。"))?;
        let description = change.description();
        if confirm {
            change.undo()?;
            state.undo.pop_back();
        }
        Ok(description)
    }
    pub fn permissions(&self) -> Permissions {
        self.state.lock().unwrap().permissions
    }
    pub fn respond(&self, run_id: u64, approval_id: u64, decision: ApprovalDecision) -> bool {
        let mut state = self.state.lock().unwrap();
        if !state
            .pending
            .as_ref()
            .is_some_and(|p| p.request.run_id == run_id && p.request.approval_id == approval_id)
        {
            return false;
        }
        let pending = state.pending.take().unwrap();
        if pending.reply.is_closed() {
            return false;
        }
        if pending.reply.send(decision).is_err() {
            return false;
        }
        if decision == ApprovalDecision::AllowSession {
            state.permissions.grant(pending.request.permission);
        }
        if decision == ApprovalDecision::Deny {
            state.denied.insert(operation_key(
                &pending.request.tool_name,
                &pending.request.arguments,
            ));
        }
        true
    }
    /// The user denied exactly this operation earlier in the run.
    pub fn was_denied(&self, call: &ToolCall) -> bool {
        let state = self.state.lock().unwrap();
        state.denied.contains(&operation_key(
            &call.function.name,
            &call.function.arguments,
        ))
    }
    /// `always_ask`: a PreToolUse hook answered "ask", so a session-wide
    /// grant does not skip the prompt.
    #[allow(clippy::too_many_arguments)]
    pub async fn request(
        &self,
        call: &ToolCall,
        review: (&Path, Option<Arc<str>>),
        permission: PermissionKind,
        always_ask: bool,
        cancellation: &CancellationToken,
        emit: &(dyn Fn(ProgressEvent) + Send + Sync),
        actor: Option<&str>,
    ) -> bool {
        let name = call.function.name.as_str();
        let arguments = call.function.arguments.as_str();
        {
            let state = self.state.lock().unwrap();
            if state.denied.contains(&operation_key(name, arguments)) {
                return false;
            }
            if !always_ask && state.permissions.allows(permission) {
                return true;
            }
        }
        // Wait for any other member's prompt to be answered first.
        let _turn = tokio::select! {
            biased;
            _ = cancellation.cancelled() => return false,
            turn = self.gate.lock() => turn,
        };
        let (request, receiver) = {
            let mut state = self.state.lock().unwrap();
            // The answer to the previous prompt may cover this call too.
            if state.denied.contains(&operation_key(name, arguments)) {
                return false;
            }
            if !always_ask && state.permissions.allows(permission) {
                return true;
            }
            state.next_id += 1;
            let request = Arc::new(ApprovalRequest {
                approval_id: state.next_id,
                run_id: state.run_id,
                call_id: call.id.clone(),
                actor: actor.map(str::to_owned),
                workspace: review.0.to_owned(),
                previous_content: review.1,
                tool_name: name.into(),
                permission,
                arguments: arguments.into(),
            });
            let (reply, receiver) = oneshot::channel();
            state.pending = Some(Pending {
                request: request.clone(),
                reply,
            });
            (request, receiver)
        };
        let _cleanup = PendingGuard {
            approvals: self.clone(),
            id: request.approval_id,
        };
        emit(ProgressEvent::ApprovalRequested {
            request: request.clone(),
        });
        let decision = tokio::select! {
            biased;
            _ = cancellation.cancelled() => None,
            response = receiver => response.ok(),
        };
        emit(ProgressEvent::ApprovalResolved {
            approval_id: request.approval_id,
            decision,
        });
        matches!(
            decision,
            Some(ApprovalDecision::AllowOnce | ApprovalDecision::AllowSession)
        )
    }
}
struct PendingGuard {
    approvals: Approvals,
    id: u64,
}
impl Drop for PendingGuard {
    fn drop(&mut self) {
        let mut state = self.approvals.state.lock().unwrap();
        if state
            .pending
            .as_ref()
            .is_some_and(|p| p.request.approval_id == self.id)
        {
            state.pending = None;
        }
    }
}

// Whitespace and JSON object-key order must not turn a denied operation into a
// fresh approval prompt. The original bytes remain in the review/execution call.
fn operation_key(name: &str, arguments: &str) -> (String, String) {
    let canonical = serde_json::from_str::<serde_json::Value>(arguments)
        .map(|value| value.to_string())
        .unwrap_or_else(|_| arguments.into());
    (name.into(), canonical)
}
