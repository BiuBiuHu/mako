//! Headless agent execution. CLI, TUI and future GUI share the same runtime.
pub mod agent;
mod approvals;
pub mod control;
pub mod events;
mod history;
pub use history::SessionSummary;
pub mod session;

pub use agent::{
    Agent, CODE_CALL_MARK, Cancelled, CompactionReport, ContextUsage, EventSink, MemberStatus, MemberView,
    RunResult, TeamSnapshot, TeamTask, ToolResultSize,
};
pub use approvals::{ApprovalDecision, ApprovalRequest};
pub use control::RuntimeHandle;
pub use events::{
    EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus, TranscriptEntry,
};
pub use session::{Session, Todo, TodoStatus};
pub use tokio_util::sync::CancellationToken;
