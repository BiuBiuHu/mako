//! Headless agent execution. CLI, TUI and future GUI share the same runtime.
pub mod agent;
pub mod control;
pub mod events;
pub mod session;

pub use agent::{Agent, Cancelled, RunResult};
pub use control::RuntimeHandle;
pub use events::{
    EventEnvelope, ProgressEvent, RuntimeCommand, RuntimeEvent, RuntimeReply, RuntimeSnapshot,
    RuntimeStatus,
};
pub use session::Session;
pub use tokio_util::sync::CancellationToken;
