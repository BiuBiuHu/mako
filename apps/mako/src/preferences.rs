//! Workspace UI preferences, containing no credentials or permissions.
use anyhow::{Result, ensure};
use mako_sdk::{Permissions, WorkspaceTools};
use serde::{Deserialize, Serialize};
use std::path::Path;
const PATH: &str = ".mako/ui.json";
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub session: Option<std::path::PathBuf>,
}
impl Preferences {
    pub fn load(root: &Path) -> Result<Option<Self>> {
        let tools = WorkspaceTools::new(root, Permissions::default())?;
        let path = if tools.root().join(PATH).exists() {
            PATH
        } else if tools.root().join(".han-agent/ui.json").exists() {
            ".han-agent/ui.json"
        } else {
            return Ok(None);
        };
        let text = tools.read_config_text(path)?;
        ensure!(text.len() <= 4096, "UI 偏好超过 4 KiB");
        let value: Self = serde_json::from_str(&text)?;
        ensure!(
            !value.model.is_empty()
                && value.model.len() <= 256
                && value.model.bytes().all(|b| (0x21..=0x7e).contains(&b)),
            "保存的模型 ID 无效"
        );
        Ok(Some(value))
    }
    pub async fn save(&self, root: &Path) -> Result<()> {
        let tools = WorkspaceTools::new(
            root,
            Permissions {
                write: true,
                ..Default::default()
            },
        )?;
        let result = tools
            .execute(
                "write_file",
                &serde_json::json!({"path":PATH,"content":serde_json::to_string_pretty(self)?})
                    .to_string(),
            )
            .await;
        ensure!(
            result["ok"] == true,
            "无法保存工作区模型偏好：{}",
            result["error"]
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn preferences_round_trip_without_secrets_or_permissions() {
        let root = tempfile::tempdir().unwrap();
        let p = Preferences {
            provider: "qwen".into(),
            model: "model-new".into(),
            session: None,
        };
        p.save(root.path()).await.unwrap();
        assert_eq!(
            Preferences::load(root.path()).unwrap().unwrap().model,
            "model-new"
        );
        let text = std::fs::read_to_string(root.path().join(PATH)).unwrap();
        assert!(!text.contains("key") && !text.contains("permission"));
    }
    #[tokio::test]
    async fn legacy_preferences_keep_session_and_new_settings_take_precedence() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(".han-agent")).unwrap();
        let legacy = r#"{"provider":"qwen","model":"legacy-model","session":".han-agent/sessions/old.session.json"}"#;
        std::fs::write(root.path().join(".han-agent/ui.json"), legacy).unwrap();
        let mut prefs = Preferences::load(root.path()).unwrap().unwrap();
        assert_eq!(prefs.model, "legacy-model");
        assert_eq!(
            prefs.session.as_deref(),
            Some(Path::new(".han-agent/sessions/old.session.json"))
        );
        prefs.model = "mako-model".into();
        prefs.save(root.path()).await.unwrap();
        assert_eq!(
            Preferences::load(root.path()).unwrap().unwrap().model,
            "mako-model"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join(".han-agent/ui.json")).unwrap(),
            legacy
        );
    }
}
