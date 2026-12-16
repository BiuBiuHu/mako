use crate::{
    RunOptions, build_agent,
    secrets::{NativeStore, SecretStore, resolve_key},
    select_provider,
};
use anyhow::{Result, ensure};
use mako_runtime::{CancellationToken, Cancelled, RuntimeHandle};
use mako_sdk::{Config, ProviderConfig, magpie};
use mako_tui::{ModelPreset, SettingsKind};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal},
    sync::{Arc, Mutex},
};

type Keys = Arc<Mutex<BTreeMap<String, (String, String)>>>;

enum Credential {
    Saved(String),
    Prompt,
    Cancelled,
}

async fn load_credential<F: std::future::Future<Output = Result<mako_tui::CredentialRecovery>>>(
    mut load: impl FnMut() -> Result<Option<String>>,
    mut recover: impl FnMut() -> F,
) -> Result<Credential> {
    loop {
        match load() {
            Ok(Some(key)) => return Ok(Credential::Saved(key)),
            Ok(None) => return Ok(Credential::Prompt),
            Err(_) => match recover().await? {
                mako_tui::CredentialRecovery::Retry => continue,
                mako_tui::CredentialRecovery::EnterKey => return Ok(Credential::Prompt),
                mako_tui::CredentialRecovery::Cancel => return Ok(Credential::Cancelled),
            },
        }
    }
}

async fn key_for(
    name: &str,
    provider: &ProviderConfig,
    keys: &Keys,
    force: bool,
) -> Result<Option<(String, String)>> {
    let id = format!("{name}|{}", provider.base_url.trim_end_matches('/'));
    if !force {
        // A magpie gateway on this machine takes any key; never prompt for one.
        if let Some(key) = magpie::gateway_key(provider) {
            return Ok(Some((key, "magpie 网关".into())));
        }
        if let Some(key) = keys.lock().unwrap().get(&id).cloned() {
            return Ok(Some(key));
        }
        let env = std::env::var(&provider.api_key_env)
            .ok()
            .filter(|key| !key.trim().is_empty());
        let source = if env.is_some() {
            "环境变量"
        } else {
            "系统凭证库"
        };
        let outcome = load_credential(
            || resolve_key(&NativeStore, name, &provider.base_url, env.clone()),
            || mako_tui::credential_recovery(name, &provider.api_key_env),
        )
        .await?;
        match outcome {
            Credential::Saved(key) => {
                let value = (key, source.to_owned());
                keys.lock().unwrap().insert(id, value.clone());
                return Ok(Some(value));
            }
            Credential::Prompt => {}
            Credential::Cancelled => return Ok(None),
        }
    }
    let title = format!("{name}/{}", provider.model);
    let saved = std::cell::Cell::new(false);
    let key = mako_tui::prompt_api_key_persisted(&title, &provider.api_key_env, |key| {
        NativeStore.save(name, &provider.base_url, key)?;
        saved.set(true);
        Ok(())
    })
    .await?;
    let value = key.map(|key| {
        (
            key,
            if saved.get() {
                "系统凭证库（本次更新）"
            } else {
                "仅本次使用"
            }
            .into(),
        )
    });
    if let Some(value) = &value {
        keys.lock().unwrap().insert(id, value.clone());
    }
    Ok(value)
}

/// Refresh every magpie gateway provider from its catalog so the model picker
/// lists the user's magpie models. `base` holds the providers as configured.
/// Returns the error of `selected`, if refreshing it failed.
async fn refresh_gateways(
    base: &Config,
    providers: &mut BTreeMap<String, ProviderConfig>,
    selected: &str,
    model: Option<&str>,
) -> Option<anyhow::Error> {
    let mut failure = None;
    for (name, configured) in &base.providers {
        if !magpie::is_gateway(configured) {
            continue;
        }
        let asked = if name == selected { model } else { None };
        let asked = asked.or_else(|| {
            providers
                .get(name)
                .map(|p| p.model.as_str())
                .filter(|m| *m != magpie::PLACEHOLDER_MODEL)
        });
        match magpie::refresh(configured, asked).await {
            Ok(provider) => {
                providers.insert(name.clone(), provider);
            }
            Err(error) if name == selected => failure = Some(error),
            Err(_) => {}
        }
    }
    failure
}

fn presets(providers: &BTreeMap<String, ProviderConfig>) -> Vec<ModelPreset> {
    providers
        .iter()
        .flat_map(|(name, p)| {
            p.model_choices().into_iter().map(|model| ModelPreset {
                provider: name.clone(),
                model,
            })
        })
        .collect()
}

pub async fn launch(
    config: Config,
    mut options: RunOptions,
    configure_key: bool,
    choose_model: bool,
    shutdown: &CancellationToken,
) -> Result<()> {
    ensure!(
        io::stdin().is_terminal() && io::stdout().is_terminal(),
        "TUI 需要交互终端；脚本请使用 run 或 serve"
    );
    let mut preference_warning = None;
    let previous = match crate::preferences::Preferences::load(&options.workspace) {
        Ok(value) => value,
        Err(_) => {
            preference_warning = Some("工作区模型偏好不可用，已使用本次配置。可用 F2 重新选择。");
            None
        }
    };
    if options.provider.is_none() && options.model.is_none() && !choose_model {
        if let Some(p) = &previous {
            if config.providers.contains_key(&p.provider) {
                options.provider = Some(p.provider.clone());
                options.model = Some(p.model.clone());
            }
        }
    }
    let base = config.clone();
    let mut config = config;
    let selected = options
        .provider
        .clone()
        .unwrap_or_else(|| config.default_provider.clone());
    if let Some(error) = refresh_gateways(
        &base,
        &mut config.providers,
        &selected,
        options.model.as_deref(),
    )
    .await
    {
        let placeholder = config
            .providers
            .get(&selected)
            .is_some_and(|p| p.model == magpie::PLACEHOLDER_MODEL);
        // Without the catalog there is no magpie model to start with; the
        // picker can still choose another provider.
        if placeholder && options.model.is_none() && !choose_model {
            return Err(error);
        }
    }
    let (mut name, mut provider) = select_provider(&config, &options)?;
    let mut providers = config.providers.clone();
    providers.insert(name.clone(), provider.clone());
    if choose_model {
        let Some(chosen) =
            mako_tui::select_model(&presets(&providers), &name, &provider.model).await?
        else {
            return Ok(());
        };
        name = chosen.provider;
        provider = providers[&name].clone();
        provider.model = chosen.model;
        if magpie::is_gateway(&provider) {
            provider = magpie::refresh(&base.providers[&name], Some(&provider.model)).await?;
        }
        providers.insert(name.clone(), provider.clone());
    }
    if options.session.is_none() {
        let tools =
            mako_sdk::WorkspaceTools::new(&options.workspace, mako_sdk::Permissions::default())?;
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = format!(".mako/sessions/conversation-{stamp}.session.json");
        options.session = Some(tools.validate_config_path(&path)?);
        options.resume = false;
    }
    let keys = Keys::default();
    let Some((key, source)) = key_for(&name, &provider, &keys, configure_key).await? else {
        return Ok(());
    };
    options.provider = Some(name.clone());
    options.model = Some(provider.model.clone());
    options.base_url = Some(provider.base_url.clone());
    let agent = build_agent(&config, &options, Some(key))?;
    let runtime = RuntimeHandle::new_interactive(agent);
    runtime.set_prompt_suggestions(config.prompt_suggestions_enabled());
    runtime.connection_info(&source, &provider.base_url);
    if let Some(hub) = runtime.mcp() {
        announce_mcp(&runtime, hub);
    }
    announce_hooks(&runtime);
    if let Some(warning) = preference_warning {
        runtime.notice(warning);
    }
    let workspace = runtime.snapshot().workspace;
    if choose_model
        && (crate::preferences::Preferences {
            provider: name.clone(),
            model: provider.model.clone(),
            session: runtime.snapshot().session_path.and_then(|p| {
                p.strip_prefix(&workspace)
                    .ok()
                    .map(std::path::Path::to_owned)
            }),
        })
        .save(&workspace)
        .await
        .is_err()
    {
        runtime.notice("模型已选择，但工作区偏好保存失败。");
    }
    let label = |name: &str, model: &str| format!("{name}/{model}");
    let title = label(&name, &provider.model);
    let providers = Arc::new(Mutex::new(providers));
    let settings = |runtime: RuntimeHandle, kind: SettingsKind| {
        let providers = providers.clone();
        let keys = keys.clone();
        let config = config.clone();
        let base = base.clone();
        let workspace = workspace.clone();
        async move {
            let current = runtime.snapshot();
            let mut available = providers.lock().unwrap().clone();
            if matches!(kind, SettingsKind::Model) {
                // Pick up models added in magpie since start-up.
                refresh_gateways(&base, &mut available, "", None).await;
            }
            let choice = match kind {
                SettingsKind::Model => {
                    let Some(choice) = mako_tui::select_model(
                        &presets(&available),
                        &current.provider,
                        &current.model,
                    )
                    .await?
                    else {
                        return Ok(None);
                    };
                    choice
                }
                SettingsKind::Credential => ModelPreset {
                    provider: current.provider,
                    model: current.model,
                },
            };
            let mut provider = available[&choice.provider].clone();
            provider.model = choice.model;
            if magpie::is_gateway(&provider) {
                if let Some(configured) = base.providers.get(&choice.provider) {
                    provider = magpie::refresh(configured, Some(&provider.model)).await?;
                }
            }
            provider.validate()?;
            let Some((key, source)) = key_for(
                &choice.provider,
                &provider,
                &keys,
                matches!(kind, SettingsKind::Credential),
            )
            .await?
            else {
                return Ok(None);
            };
            let model = provider.model.clone();
            let client = mako_sdk::provider::build(provider.clone(), key, config.timeout_secs)?;
            runtime.switch_model(client, &choice.provider, &model)?;
            runtime.connection_info(&source, &provider.base_url);
            providers
                .lock()
                .unwrap()
                .insert(choice.provider.clone(), provider);
            if (crate::preferences::Preferences {
                provider: choice.provider.clone(),
                model: model.clone(),
                session: runtime.snapshot().session_path.and_then(|p| {
                    p.strip_prefix(&workspace)
                        .ok()
                        .map(std::path::Path::to_owned)
                }),
            })
            .save(&workspace)
            .await
            .is_err()
            {
                runtime.notice("模型已切换，但工作区偏好保存失败；下次启动请重新选择。");
            }
            Ok(Some(format!("{}/{model}", choice.provider)))
        }
    };
    let result = tokio::select! {
        result=mako_tui::run_configurable(runtime.clone(),&title,settings)=>result,
        _=shutdown.cancelled()=>Err(Cancelled.into()),
    };
    runtime.shutdown().await;
    let current = runtime.snapshot();
    let preferences = crate::preferences::Preferences {
        provider: current.provider,
        model: current.model,
        session: current.session_path.and_then(|p| {
            p.strip_prefix(&workspace)
                .ok()
                .map(std::path::Path::to_owned)
        }),
    };
    if preferences.save(&workspace).await.is_err() {
        eprintln!("工作区偏好保存失败；已有会话文件保留，可通过 --session / --resume 恢复。");
    }
    result
}

/// Project hooks never run silently: say they exist and how to enable them.
fn announce_hooks(runtime: &RuntimeHandle) {
    let hooks = runtime.hooks();
    let warnings = hooks.warnings();
    if !warnings.is_empty() {
        runtime.notice(format!(
            "hooks 配置有问题，已跳过出错的条目：\n{}",
            warnings.join("\n")
        ));
    }
    let untrusted = hooks.untrusted();
    if !untrusted.is_empty() {
        runtime.notice(format!(
            "发现项目 hooks：{} 个（.mako/settings*.json）。它们会在本机执行命令，输入 /hooks 查看，确认可信后输入 /hooks trust 启用（仅本次会话）。",
            untrusted.len()
        ));
    }
}

/// Project servers never start silently; configured ones report when ready.
fn announce_mcp(runtime: &RuntimeHandle, hub: Arc<mako_sdk::McpHub>) {
    let untrusted = hub.untrusted();
    if !untrusted.is_empty() {
        let list = untrusted
            .iter()
            .map(|(name, file, summary)| format!("{name}（{}：{summary}）", file.display()))
            .collect::<Vec<_>>()
            .join("；");
        runtime.notice(format!(
            "发现项目 MCP 服务器：{list}。它们会在本机执行命令，确认可信后输入 /mcp trust 启动（仅本次会话）。"
        ));
    }
    let runtime = runtime.clone();
    tokio::spawn(async move {
        hub.ready().await;
        let (servers, _) = hub.status();
        let failed: Vec<_> = servers
            .iter()
            .filter(|s| matches!(s.status, mako_sdk::mcp::Status::Failed(_)))
            .map(|s| s.name.as_str())
            .collect();
        let tools: usize = servers.iter().map(|s| s.tools.len()).sum();
        if !failed.is_empty() {
            runtime.notice(format!(
                "MCP 服务器连接失败：{}；输入 /mcp 查看原因。",
                failed.join("、")
            ));
        } else if tools > 0 {
            runtime.notice(format!("MCP 已就绪：{tools} 个工具；输入 /mcp 查看。"));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_tui::CredentialRecovery;
    use std::future::ready;

    #[tokio::test]
    async fn locked_store_can_retry_or_cancel_without_replacing_a_key() {
        let mut reads = 0;
        let value = load_credential(
            || {
                reads += 1;
                if reads == 1 {
                    anyhow::bail!("locked")
                }
                Ok(Some("fixture".into()))
            },
            || ready(Ok(CredentialRecovery::Retry)),
        )
        .await
        .unwrap();
        assert!(matches!(value,Credential::Saved(key) if key=="fixture"));
        assert_eq!(reads, 2);
        let denied = || anyhow::bail!("denied");
        assert!(matches!(
            load_credential(denied, || ready(Ok(CredentialRecovery::Cancel)))
                .await
                .unwrap(),
            Credential::Cancelled
        ));
        assert!(matches!(
            load_credential(denied, || ready(Ok(CredentialRecovery::EnterKey)))
                .await
                .unwrap(),
            Credential::Prompt
        ));
        assert!(matches!(
            load_credential(|| Ok(None), || ready(Ok(CredentialRecovery::Cancel)))
                .await
                .unwrap(),
            Credential::Prompt
        ));
    }
}
