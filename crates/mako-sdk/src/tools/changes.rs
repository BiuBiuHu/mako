//! A short-lived record for local review and undo. Never sent to the model.
use super::*;
use std::sync::Arc;

pub struct FileChange {
    root: PathBuf,
    relative: String,
    before: Option<Arc<str>>,
    after: String,
}

impl FileChange {
    pub(super) fn prepare(
        tools: &WorkspaceTools,
        name: &str,
        arguments: &str,
    ) -> Result<Option<Self>> {
        if !matches!(name, "write_file" | "edit_file") {
            return Ok(None);
        }
        let args: Value = serde_json::from_str(arguments)?;
        let relative = args["path"].as_str().context("缺少文件路径")?;
        let path = tools.resolve(relative, true)?;
        let before = if path.try_exists()? {
            Some(Arc::<str>::from(tools.read_text(&path)?))
        } else {
            None
        };
        let after = if name == "write_file" {
            args["content"].as_str().context("缺少文件内容")?.to_owned()
        } else {
            let original = before.as_deref().context("编辑目标不存在")?;
            let old = args["old_text"].as_str().context("缺少 old_text")?;
            let new = args["new_text"].as_str().context("缺少 new_text")?;
            ensure!(
                !old.is_empty() && original.matches(old).count() == 1,
                "old_text 必须恰好匹配一次，请增加上下文后重试"
            );
            original.replacen(old, new, 1)
        };
        ensure!(after.len() as u64 <= MAX_FILE, "写入内容超过 2 MiB");
        Ok(Some(Self {
            root: tools.root.clone(),
            relative: relative.to_owned(),
            before,
            after,
        }))
    }
    pub fn previous(&self) -> Option<Arc<str>> {
        self.before.clone()
    }
    pub fn description(&self) -> String {
        let action = if self.before.is_some() {
            "恢复写入前的内容"
        } else {
            "删除本次新建的文件"
        };
        format!("{action} · {:?}", self.relative)
    }
    pub fn changed(&self) -> bool {
        self.before.as_deref() != Some(self.after.as_str())
    }
    fn checked(&self, expected: Option<&str>) -> Result<(WorkspaceTools, PathBuf)> {
        let tools = WorkspaceTools::new(&self.root, Permissions::default())?;
        ensure!(tools.root() == self.root, "项目目录已变化");
        let path = tools.resolve(&self.relative, true)?;
        let matches = match expected {
            Some(text) => path.try_exists()? && tools.read_text(&path)? == text,
            None => !path.try_exists()?,
        };
        ensure!(
            matches,
            "文件已被其他操作修改，已停止以保护当前内容：{:?}",
            self.relative
        );
        Ok((tools, path))
    }
    pub fn validate_before_write(&self) -> Result<()> {
        self.checked(self.before.as_deref()).map(|_| ())
    }
    pub fn undo(&self) -> Result<()> {
        let (tools, path) = self.checked(Some(&self.after))?;
        if let Some(text) = &self.before {
            tools.write_text(&path, text)
        } else {
            std::fs::remove_file(path)?;
            Ok(())
        }
    }
}
