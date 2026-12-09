use crate::{
    RunOptions, build_agent,
    secrets::{NativeStore, SecretStore, resolve_key},
    select_provider,
};
use anyhow::{Result, ensure};
use han_agent_runtime::{CancellationToken, Cancelled, RuntimeHandle};
use han_agent_sdk::{Config, OpenAiCompatible, ProviderConfig};
use han_agent_tui::{ModelPreset, SettingsKind};
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal},
    sync::{Arc, Mutex},
};

type Keys = Arc<Mutex<BTreeMap<String, (String, String)>>>;

async fn key_for(
    name: &str,
    provider: &ProviderConfig,
    keys: &Keys,
    force: bool,
) -> Result<Option<(String, String)>> {
    let id = format!("{name}|{}", provider.base_url.trim_end_matches('/'));
    if !force {
        if let Some(key) = keys.lock().unwrap().get(&id).cloned() {
            return Ok(Some(key));
        }
        #[cfg(target_os = "macos")]
        if std::env::var(&provider.api_key_env)
            .ok()
            .is_none_or(|v| v.trim().is_empty())
        {
            eprintln!(
                "正在检查系统凭证库。若出现‘登录钥匙串’授权弹窗，请输入 Mac 登录密码；API Key 在程序表单中填写。"
            );
        }
        // A locked/unavailable store leads to an actionable input form. Its save
        // callback reports failure in-place; the user may explicitly choose Ctrl+R.
        if let Ok(Some(key)) = resolve_key(
            &NativeStore,
            name,
            &provider.base_url,
            std::env::var(&provider.api_key_env).ok(),
        ) {
            let source = if std::env::var(&provider.api_key_env)
                .ok()
                .is_some_and(|v| !v.trim().is_empty())
            {
                "环境变量"
            } else {
                "系统凭证库"
            }
            .to_owned();
            let value = (key, source);
            keys.lock().unwrap().insert(id, value.clone());
            return Ok(Some(value));
        }
    }
    let title = format!("{name}/{}", provider.model);
    let saved = std::cell::Cell::new(false);
    let key = han_agent_tui::prompt_api_key_persisted(&title, &provider.api_key_env, |key| {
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

fn presets(providers: &BTreeMap<String, ProviderConfig>) -> Vec<ModelPreset> {
    providers
        .iter()
        .map(|(name, p)| ModelPreset {
            provider: name.clone(),
            model: p.model.clone(),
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
    let (mut name, mut provider) = select_provider(&config, &options)?;
    let mut providers = config.providers.clone();
    providers.insert(name.clone(), provider.clone());
    if choose_model {
        let Some(chosen) =
            han_agent_tui::select_model(&presets(&providers), &name, &provider.model).await?
        else {
            return Ok(());
        };
        name = chosen.provider;
        provider = providers[&name].clone();
        provider.model = chosen.model;
        providers.insert(name.clone(), provider.clone());
    }
    if options.session.is_none() {
        let tools = han_agent_sdk::WorkspaceTools::new(
            &options.workspace,
            han_agent_sdk::Permissions::default(),
        )?;
        let restored = previous
            .as_ref()
            .filter(|p| p.provider == name && p.model == provider.model)
            .and_then(|p| p.session.as_ref())
            .and_then(|path| {
                let path = tools.validate_config_path(path.to_str()?).ok()?;
                han_agent_runtime::Session::load(&path, &name, &provider.model, tools.root())
                    .ok()
                    .map(|_| path)
            });
        if let Some(path) = restored {
            options.session = Some(path);
            options.resume = true;
        } else {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            options.session = Some(tools.validate_config_path(&format!(
                ".han-agent/sessions/conversation-{stamp}.session.json"
            ))?);
            options.resume = false;
        }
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
    runtime.connection_info(&source, &provider.base_url);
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
        let workspace = workspace.clone();
        async move {
            let current = runtime.snapshot();
            let available = providers.lock().unwrap().clone();
            let choice = match kind {
                SettingsKind::Model => {
                    let Some(choice) = han_agent_tui::select_model(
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
            let client = OpenAiCompatible::new(provider.clone(), key, config.timeout_secs)?;
            runtime.switch_model(Box::new(client), &choice.provider, &model)?;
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
        result=han_agent_tui::run_configurable(runtime.clone(),&title,settings)=>result,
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
