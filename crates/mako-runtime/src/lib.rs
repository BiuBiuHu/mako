//! Headless agent execution. CLI, TUI and future GUI share the same runtime.
pub mod agent;
mod approvals;
pub mod control;
pub mod events;
pub mod session;

pub use agent::{Agent, Cancelled, CompactionReport, ContextUsage, RunResult, ToolResultSize};
pub use approvals::{ApprovalDecision, ApprovalRequest};
pub use control::RuntimeHandle;
pub use events::{
    EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus, TranscriptEntry,
};
pub use session::{Session, Todo, TodoStatus};
pub use tokio_util::sync::CancellationToken;
