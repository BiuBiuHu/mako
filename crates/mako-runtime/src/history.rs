use crate::{RuntimeHandle, Session};
use anyhow::{Context, Result, ensure};
use mako_sdk::{Permissions, WorkspaceTools};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

const ROOTS: [&str; 2] = [".mako/sessions", ".han-agent/sessions"];

pub struct SessionSummary {
    pub path: PathBuf,
    pub title: String,
    pub model: String,
    pub modified: SystemTime,
}

pub(crate) fn checked_path(root: &Path, relative: &Path) -> Result<PathBuf> {
    ensure!(
        ROOTS
            .iter()
            .any(|dir| relative.parent() == Some(Path::new(dir))),
        "只能恢复当前项目会话目录中的文件"
    );
    let name = relative.to_str().context("无效的会话路径")?;
    ensure!(name.ends_with(".session.json"), "无效的会话文件名");
    let path = WorkspaceTools::new(root, Permissions::default())?.validate_config_path(name)?;
    ensure!(fs::symlink_metadata(&path)?.is_file(), "必须是普通会话文件");
    Ok(path)
}

impl RuntimeHandle {
    pub fn recent_sessions(&self) -> Result<Vec<SessionSummary>> {
        let snapshot = self.snapshot();
        let root = &snapshot.workspace;
        let tools = WorkspaceTools::new(root, Permissions::default())?;
        let current = snapshot
            .session_path
            .and_then(|path| path.canonicalize().ok());
        let mut paths = Vec::new();
        for dir in ROOTS {
            let folder = tools.validate_config_path(dir)?;
            if !folder.try_exists()? {
                continue;
            }
            for entry in fs::read_dir(folder)?.flatten() {
                let path = entry.path();
                if !entry
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".session.json")
                    || current.as_ref() == Some(&path)
                    || !entry.file_type().is_ok_and(|t| t.is_file())
                {
                    continue;
                }
                if let Ok(time) = entry.metadata().and_then(|m| m.modified()) {
                    paths.push((time, Path::new(dir).join(entry.file_name())));
                }
            }
        }
        paths.sort_unstable_by(|a, b| b.cmp(a));
        let mut rows = Vec::new();
        for (modified, path) in paths {
            let Ok(full) = checked_path(root, &path) else {
                continue;
            };
            let Ok(session) = Session::read(&full, root) else {
                continue;
            };
            let Some(first) = session
                .messages
                .iter()
                .filter(|m| m.role == "user")
                .find_map(|m| m.content.as_deref())
            else {
                continue;
            };
            let title = first
                .split_whitespace()
                .take(40)
                .collect::<Vec<_>>()
                .join(" ");
            rows.push(SessionSummary {
                path,
                modified,
                title: title.chars().take(100).collect(),
                model: format!("{}/{}", session.provider, session.model),
            });
            if rows.len() == 50 {
                break;
            }
        }
        Ok(rows)
    }
}
