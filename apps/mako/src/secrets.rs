//! Native credential storage belongs to the host, never to SDK tools or sessions.
use anyhow::{Result, bail};

pub trait SecretStore {
    fn load(&self, provider: &str, endpoint: &str) -> Result<Option<String>>;
    #[cfg(any(feature = "tui", test))]
    fn save(&self, provider: &str, endpoint: &str, secret: &str) -> Result<()>;
}

pub struct NativeStore;

fn account(provider: &str, endpoint: &str) -> String {
    format!("{provider}|{}", endpoint.trim_end_matches('/'))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn entry(provider: &str, endpoint: &str) -> Result<keyring::Entry> {
    // Keep the legacy service identity so upgrades preserve saved keys and ACLs.
    keyring::Entry::new("han-agent.api-key", &account(provider, endpoint))
        .map_err(|_| anyhow::anyhow!("无法创建系统凭证库条目"))
}

impl SecretStore for NativeStore {
    fn load(&self, provider: &str, endpoint: &str) -> Result<Option<String>> {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        match entry(provider, endpoint)?.get_password() {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            // Credential errors can carry raw bytes: never log or display them.
            Err(_) => bail!(
                "系统凭证库读取失败。请解锁钥匙串/凭据管理器/Secret Service 后重试，或设置环境变量"
            ),
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        bail!("此平台尚未接入持久化系统凭证库：{provider} / {endpoint}")
    }

    #[cfg(any(feature = "tui", test))]
    fn save(&self, provider: &str, endpoint: &str, secret: &str) -> Result<()> {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            entry(provider, endpoint)?
                .set_password(secret)
                .map_err(|_| {
                    anyhow::anyhow!("保存失败：请解锁系统凭证库并重试；Key 未写入项目文件")
                })?;
            Ok(())
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = secret;
            bail!("此平台尚未接入持久化系统凭证库：{provider} / {endpoint}")
        }
    }
}

pub fn resolve_key(
    store: &impl SecretStore,
    provider: &str,
    endpoint: &str,
    environment: Option<String>,
) -> Result<Option<String>> {
    if let Some(key) = environment.filter(|s| !s.trim().is_empty()) {
        return Ok(Some(key));
    }
    store.load(provider, endpoint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};
    #[derive(Default)]
    struct Memory(RefCell<BTreeMap<String, String>>);
    impl SecretStore for Memory {
        fn load(&self, p: &str, e: &str) -> Result<Option<String>> {
            Ok(self.0.borrow().get(&account(p, e)).cloned())
        }
        fn save(&self, p: &str, e: &str, k: &str) -> Result<()> {
            self.0.borrow_mut().insert(account(p, e), k.into());
            Ok(())
        }
    }
    #[test]
    fn credentials_are_scoped_to_provider_and_endpoint_and_can_be_replaced() {
        let store = Memory::default();
        store.save("qwen", "https://one/v1/", "first").unwrap();
        assert_eq!(
            resolve_key(&store, "qwen", "https://one/v1", None)
                .unwrap()
                .as_deref(),
            Some("first")
        );
        assert!(store.load("qwen", "https://two/v1").unwrap().is_none());
        assert!(store.load("glm", "https://one/v1").unwrap().is_none());
        store.save("qwen", "https://one/v1", "updated").unwrap();
        assert_eq!(
            store.load("qwen", "https://one/v1").unwrap().as_deref(),
            Some("updated")
        );
        assert_eq!(
            resolve_key(&store, "qwen", "https://one/v1", Some("env".into()))
                .unwrap()
                .as_deref(),
            Some("env")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "explicit native Keychain acceptance; creates and deletes a fixture entry"]
    fn native_keychain_roundtrip() {
        let p = format!("acceptance-{}", std::process::id());
        let store = NativeStore;
        store
            .save(&p, "https://fixture.invalid/v1", "fixture-not-a-real-key")
            .unwrap();
        assert_eq!(
            NativeStore
                .load(&p, "https://fixture.invalid/v1")
                .unwrap()
                .as_deref(),
            Some("fixture-not-a-real-key")
        );
        entry(&p, "https://fixture.invalid/v1")
            .unwrap()
            .delete_credential()
            .unwrap();
        assert!(
            store
                .load(&p, "https://fixture.invalid/v1")
                .unwrap()
                .is_none()
        );
    }
}
