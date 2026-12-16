//! UI-independent model protocols, provider configuration and extensible tools.
pub mod config;
pub mod hooks;
pub mod image;
pub mod magpie;
pub mod mcp;
pub mod project;
pub mod provider;
pub mod tools;
pub mod web;

pub use config::{Config, ProviderConfig};
pub use image::ImageRef;
pub use provider::{
    AnthropicMessages, Completion, Message, ModelProvider, OpenAiCompatible, PromptCache,
    StreamDelta, StreamInterrupted,
};
pub use tools::{PermissionKind, Permissions, ToolExecutor, WorkspaceTools};

pub use hooks::{HookEvent, HookOutcome, Hooks};
pub use mcp::{McpHub, McpTools};
pub use project::{ProjectContext, ProjectItem};
pub use web::{WebConfig, WebTools};
