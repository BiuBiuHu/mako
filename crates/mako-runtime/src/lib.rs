//! Headless agent execution. CLI, TUI and future GUI share the same runtime.
pub mod agent;
mod approvals;
pub mod control;
pub mod events;
mod history;
pub use history::SessionSummary;
pub mod session;

pub use agent::{
    Agent, CODE_CALL_MARK, CacheStats, Cancelled, CompactionReport, ContextUsage, EventSink,
    GoalAction, GoalLimits, MemberStatus, MemberView, RunResult, Suggestion, SuggestionRequest,
    TeamSnapshot, TeamTask, ToolResultSize, parse_goal_command,
};
pub use approvals::{ApprovalDecision, ApprovalRequest};
pub use control::RuntimeHandle;
pub use events::{
    EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus, TranscriptEntry,
};
pub use session::{Goal, GoalStatus, Session, Todo, TodoStatus};
pub use tokio_util::sync::CancellationToken;
