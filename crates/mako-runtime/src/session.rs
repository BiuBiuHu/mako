use std::{
    collections::HashSet,
    io::{Read, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use mako_sdk::provider::Message;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    pub version: u32,
    pub provider: String,
    pub model: String,
    pub workspace: PathBuf,
    pub messages: Vec<Message>,
    /// The agent's task list; see docs/todos-plan-mode.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<Todo>,
    /// The user's long-running goal; see docs/goal-mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Goal>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Goal {
    pub objective: String,
    pub status: GoalStatus,
    /// Turns in the current (or last) goal run; reset by resume.
    pub turns: u32,
    pub total_turns: u32,
    pub max_turns: u32,
    pub tokens_used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<u64>,
    pub elapsed_secs: u64,
    /// Why the status last changed, or the model's evidence summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalStatus {
    Active,
    Paused,
    Complete,
    Blocked,
    BudgetLimited,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Todo {
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

impl Session {
    pub fn load(path: &Path, provider: &str, model: &str, workspace: &Path) -> Result<Self> {
        let session = Self::read(path, workspace)?;
        ensure!(
            session.provider == provider && session.model == model,
            "会话使用 {}/{}，请先按 F2 切换到该模型",
            session.provider,
            session.model
        );
        Ok(session)
    }

    pub(crate) fn read(path: &Path, workspace: &Path) -> Result<Self> {
        let file = std::fs::File::open(path).context("无法读取会话")?;
        let mut bytes = Vec::new();
        file.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 16 * 1024 * 1024, "会话超过 16 MiB");
        let session: Self = serde_json::from_slice(&bytes).context("会话格式错误")?;
        ensure!(session.version == 1, "不支持的会话版本");
        ensure!(session.workspace == workspace, "会话工作目录不匹配");
        session.validate()?;
        Ok(session)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.messages.first().is_some_and(|m| m.role == "system"),
            "会话缺少 system 消息"
        );
        let mut pending = HashSet::new();
        let mut seen = HashSet::new();
        for (index, message) in self.messages.iter().enumerate() {
            ensure!(
                message.role != "system" || index == 0,
                "会话包含额外 system 消息"
            );
            if message.role == "tool" {
                let id = message
                    .tool_call_id
                    .as_deref()
                    .context("tool 消息缺少 ID")?;
                ensure!(pending.remove(id), "tool 消息缺少对应调用或重复");
                ensure!(message.tool_calls.is_empty(), "tool 消息不能发起工具调用");
            } else {
                ensure!(pending.is_empty(), "工具调用结果不完整");
                ensure!(
                    matches!(message.role.as_str(), "system" | "user" | "assistant"),
                    "未知消息 role"
                );
                ensure!(
                    message.tool_call_id.is_none(),
                    "非 tool 消息不能包含 tool_call_id"
                );
                ensure!(
                    message.tool_calls.is_empty() || message.role == "assistant",
                    "只有 assistant 可以调用工具"
                );
                for call in &message.tool_calls {
                    ensure!(
                        call.kind == "function"
                            && !call.id.is_empty()
                            && seen.insert(call.id.as_str()),
                        "会话工具 ID 或类型无效"
                    );
                    pending.insert(call.id.as_str());
                }
            }
        }
        ensure!(pending.is_empty(), "工具调用结果不完整");
        Ok(())
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temp, self)?;
        temp.flush()?;
        temp.as_file().sync_all()?;
        temp.persist(path).context("无法保存会话")?;
        Ok(())
    }
}
