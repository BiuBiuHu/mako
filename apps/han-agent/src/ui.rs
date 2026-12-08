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

type Keys = Arc<Mutex<BTreeMap<String, String>>>;

async fn key_for(
    name: &str,
    provider: &ProviderConfig,
    keys: &Keys,
    force: bool,
) -> Result<Option<String>> {
    let id = format!("{name}|{}", provider.base_url.trim_end_matches('/'));
    if !force {
        if let Some(key) = keys.lock().unwrap().get(&id).cloned() {
            return Ok(Some(key));
        }
        // A locked/unavailable store leads to an actionable input form. Its save
        // callback reports failure in-place; the user may explicitly choose Ctrl+R.
        if let Ok(Some(key)) = resolve_key(
            &NativeStore,
            name,
            &provider.base_url,
            std::env::var(&provider.api_key_env).ok(),
        ) {
            keys.lock().unwrap().insert(id, key.clone());
            return Ok(Some(key));
        }
    }
    let title = format!("{name}/{}", provider.model);
    let key = han_agent_tui::prompt_api_key_persisted(&title, &provider.api_key_env, |key| {
        NativeStore.save(name, &provider.base_url, key)
    })
    .await?;
    if let Some(key) = &key {
        keys.lock().unwrap().insert(id, key.clone());
    }
    Ok(key)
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
    let keys = Keys::default();
    let Some(key) = key_for(&name, &provider, &keys, configure_key).await? else {
        return Ok(());
    };
    options.provider = Some(name.clone());
    options.model = Some(provider.model.clone());
    options.base_url = Some(provider.base_url.clone());
    let agent = build_agent(&config, &options, Some(key))?;
    let runtime = RuntimeHandle::new(agent);
    let label = |name: &str, model: &str| {
        format!(
            "{name}/{model} | 写入={} shell={}",
            options.allow_write, options.allow_shell
        )
    };
    let title = label(&name, &provider.model);
    let providers = Arc::new(Mutex::new(providers));
    let settings = |runtime: RuntimeHandle, kind: SettingsKind| {
        let providers = providers.clone();
        let keys = keys.clone();
        let config = config.clone();
        let write = options.allow_write;
        let shell = options.allow_shell;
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
            let Some(key) = key_for(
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
            providers
                .lock()
                .unwrap()
                .insert(choice.provider.clone(), provider);
            Ok(Some(format!(
                "{}/{model} | 写入={write} shell={shell}",
                choice.provider
            )))
        }
    };
    let result = tokio::select! {
        result=han_agent_tui::run_configurable(runtime.clone(),&title,settings)=>result,
        _=shutdown.cancelled()=>Err(Cancelled.into()),
    };
    runtime.shutdown().await;
    result
}
