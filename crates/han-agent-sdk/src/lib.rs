//! UI-independent model protocols, provider configuration and extensible tools.
pub mod config;
pub mod project;
pub mod provider;
pub mod tools;

pub use config::{Config, ProviderConfig};
pub use provider::{Completion, Message, ModelProvider, OpenAiCompatible};
pub use tools::{PermissionKind, Permissions, ToolExecutor, WorkspaceTools};

pub use project::{ProjectContext, ProjectItem};
