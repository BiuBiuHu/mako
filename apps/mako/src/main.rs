use std::{io::Write, path::PathBuf};

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use mako_runtime::{
    Agent, CancellationToken, Cancelled, ProgressEvent, RunResult, RuntimeEvent, RuntimeHandle,
    RuntimeStatus,
};
use mako_sdk::{
    config::{Config, ProviderConfig},
    tools::{Permissions, WorkspaceTools},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt};
mod bridge;
#[cfg(feature = "tui")]
mod preferences;
mod providers;
mod secrets;
#[cfg(feature = "tui")]
mod ui;
mod update;

#[derive(Parser)]
#[command(version, about = "Rust coding agent，默认使用 Qwen4-Max")]
struct Cli {
    /// 配置路径；不指定时读取 ~/.mako/config.toml（可用 MAKO_HOME 改目录），没有则用内置配置；从不自动加载工作区配置
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// 检查或安装 GitHub Release；不需要 Rust，不修改会话和密钥
    Update(update::Options),
    /// 生成 TOML 配置模板（不会覆盖已有文件）
    Init {
        /// 模板路径；默认 mako.toml
        #[arg(long, conflicts_with = "user")]
        path: Option<PathBuf>,
        /// 生成用户配置 ~/.mako/config.toml，之后每次启动自动加载
        #[arg(long)]
        user: bool,
    },
    /// 列出 provider、协议、模型及所需环境变量（不会显示密钥）；用 add 添加自己的
    Providers {
        #[command(subcommand)]
        action: Option<providers::Action>,
    },
    /// 执行一次编码任务；prompt 使用 - 时从 stdin 读取
    Run {
        #[command(flatten)]
        options: RunOptions,
        /// 随任务发送图片（可重复，最多 8 张）；需要支持视觉的模型
        #[arg(long = "image", value_name = "PATH")]
        images: Vec<PathBuf>,
        /// 目标模式：把 prompt 当作目标，自主多轮推进直到达成、受阻或预算用完
        #[arg(long, conflicts_with = "images")]
        goal: bool,
        /// 目标模式轮数上限（默认 20，最多 200）
        #[arg(long, requires = "goal", value_name = "N")]
        goal_turns: Option<u32>,
        /// 目标模式累计 token 预算
        #[arg(long, requires = "goal", value_name = "N")]
        goal_tokens: Option<u64>,
        prompt: String,
    },
    /// 全屏终端界面（聊天、工具记录、任务取消）
    #[cfg(feature = "tui")]
    Tui {
        #[command(flatten)]
        options: RunOptions,
        /// 在终端界面重新输入 API Key，覆盖本次启动的环境变量值
        #[arg(long)]
        configure_key: bool,
        /// 启动时打开厂商/模型选择面板；聊天中也可按 F2
        #[arg(long)]
        select_model: bool,
    },
    /// JSONL 本地子进程接口，供 MyGo GUI 等客户端连接
    Serve {
        #[command(flatten)]
        options: RunOptions,
        /// 通过 Runtime 协议请求权限，客户端必须响应 approve 命令
        #[arg(long)]
        ask_permissions: bool,
    },
    /// 多轮交互；/exit 退出，/help 查看帮助
    Chat {
        #[command(flatten)]
        options: RunOptions,
    },
}

#[derive(Args)]
struct RunOptions {
    #[arg(long)]
    provider: Option<String>,
    #[arg(long)]
    model: Option<String>,
    /// API base URL，可用百炼工作空间专属地址
    #[arg(long)]
    base_url: Option<String>,
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// 允许写入和编辑工作区文件
    #[arg(long)]
    allow_write: bool,
    /// 允许执行 shell（完整用户权限，可修改工作区以外文件）
    #[arg(long)]
    allow_shell: bool,
    /// 允许调用 MCP 外部工具（非交互模式；交互模式下按次审批）
    #[arg(long)]
    allow_mcp: bool,
    /// 允许联网：web_fetch 读取网页、web_search 调用搜索 API（非交互模式；交互模式下按次审批）
    #[arg(long)]
    allow_web: bool,
    /// 启动工作区 .mcp.json / .mako/mcp.json 中的 MCP 服务器（会在本机执行其中的命令）
    #[arg(long)]
    trust_project_mcp: bool,
    /// 启用工作区 .mako/settings.json / .mako/settings.local.json 中的 hooks（会在本机执行其中的命令）
    #[arg(long)]
    trust_project_hooks: bool,
    /// 打开 Code Mode：模型写 JavaScript 批量调用工具和 MCP（交互中用 /code、/code off 切换）
    #[arg(long)]
    code_mode: bool,
    #[arg(long)]
    max_steps: Option<usize>,
    /// 保存会话；文件含提示词、文件内容和模型扩展字段
    #[arg(long)]
    session: Option<PathBuf>,
    /// 从 --session 指定的会话恢复
    #[arg(long, requires = "session")]
    resume: bool,
    /// run 模式输出 JSON，便于脚本处理
    #[arg(long)]
    json: bool,
    /// 开启团队模式：模型可创建最多 4 个并行队友（也可在会话中用 /team 开启）
    #[arg(long)]
    team: bool,
}

impl RunOptions {
    #[cfg(feature = "tui")]
    fn parse_default() -> Self {
        Self {
            provider: None,
            model: None,
            base_url: None,
            workspace: PathBuf::from("."),
            allow_write: false,
            allow_shell: false,
            allow_mcp: false,
            allow_web: false,
            trust_project_mcp: false,
            trust_project_hooks: false,
            code_mode: false,
            max_steps: None,
            session: None,
            resume: false,
            json: false,
            team: false,
        }
    }
}

/// `mako init` template. Everything is commented out: an empty file means
/// "built-in defaults", and only what the user uncomments overrides them, so
/// later releases can still update the built-in catalog.
const CONFIG_TEMPLATE: &str = include_str!("config_template.toml");

fn select_provider(config: &Config, options: &RunOptions) -> Result<(String, ProviderConfig)> {
    let name = options
        .provider
        .as_deref()
        .unwrap_or(&config.default_provider);
    let mut provider_config = config.select(name)?;
    if let Some(model) = &options.model {
        provider_config.model = model.clone();
    }
    if let Some(base_url) = &options.base_url {
        provider_config.base_url = base_url.clone();
    }
    provider_config.validate()?;
    Ok((name.to_owned(), provider_config))
}

fn build_agent(
    config: &Config,
    options: &RunOptions,
    supplied_key: Option<String>,
) -> Result<Agent> {
    let (name, provider_config) = select_provider(config, options)?;
    let key = match supplied_key.or_else(|| mako_sdk::magpie::gateway_key(&provider_config)) {
        Some(key) => key,
        None => secrets::resolve_key(
            &secrets::NativeStore,
            &name,
            &provider_config.base_url,
            std::env::var(&provider_config.api_key_env).ok(),
        )?
        .with_context(|| {
            format!(
                "请设置 {} 或运行 TUI 保存 API Key",
                provider_config.api_key_env
            )
        })?,
    };
    let model = provider_config.model.clone();
    let provider = mako_sdk::provider::build(provider_config, key, config.timeout_secs)?;
    let workspace = WorkspaceTools::new(
        &options.workspace,
        Permissions {
            write: options.allow_write,
            shell: options.allow_shell,
            mcp: options.allow_mcp,
            web: options.allow_web,
        },
    )?;
    // Servers connect in the background; each run waits until they are ready.
    let root = workspace.root().to_owned();
    let hub = mako_sdk::McpHub::new(
        workspace.root(),
        &config.mcp_servers,
        options.trust_project_mcp,
    );
    let tools =
        mako_sdk::WebTools::new(mako_sdk::McpTools::new(workspace, hub), config.web.clone())?;
    let steps = options.max_steps.unwrap_or(config.max_steps);
    ensure!((1..=1000).contains(&steps), "max_steps 应为 1..=1000");
    let mut agent = Agent::new(
        provider,
        tools,
        &name,
        &model,
        steps,
        mako_sdk::config::DEFAULT_MAX_CONTEXT_BYTES,
    );
    agent.set_max_context_bytes(config.max_context_bytes);
    if let Some(tokens) = config.max_context_tokens {
        agent.set_max_context_tokens(tokens);
    }
    agent.set_hooks(std::sync::Arc::new(mako_sdk::Hooks::load(
        &root,
        &config.hooks,
        options.trust_project_hooks,
        true,
    )));
    agent.set_team_mode(options.team);
    agent.set_code_mode(options.code_mode);
    if let Some(path) = &options.session {
        agent.set_session(path, options.resume)?;
    }
    Ok(agent)
}

/// Fill a magpie gateway provider from the gateway's catalog (model list,
/// context window, vision) before the agent is built. See docs/magpie.
async fn prepare_magpie(config: &mut Config, options: &RunOptions) -> Result<()> {
    use mako_sdk::magpie;
    let name = options
        .provider
        .clone()
        .unwrap_or_else(|| config.default_provider.clone());
    let Some(mut base) = config
        .providers
        .get(&name)
        .filter(|p| magpie::is_gateway(p))
        .cloned()
    else {
        return Ok(());
    };
    if let Some(url) = &options.base_url {
        base.base_url = url.clone();
    }
    match magpie::refresh(&base, options.model.as_deref()).await {
        Ok(provider) => {
            config.providers.insert(name, provider);
        }
        // Without the catalog there is no model to ask for.
        Err(error) if base.model == magpie::PLACEHOLDER_MODEL && options.model.is_none() => {
            return Err(error);
        }
        Err(error) => eprintln!("[magpie] 读取模型目录失败，按配置继续：{error:#}"),
    }
    Ok(())
}

/// Project hooks never run silently; non-interactive hosts can only point at the flag.
fn hook_hints(runtime: &RuntimeHandle) {
    let hooks = runtime.hooks();
    for warning in hooks.warnings() {
        eprintln!("[hooks] {warning}");
    }
    let untrusted = hooks.untrusted();
    if !untrusted.is_empty() {
        eprintln!(
            "[hooks] 未启用项目 hooks（{} 个，来自 .mako/settings*.json）；确认可信后加 --trust-project-hooks",
            untrusted.len()
        );
    }
}

/// Non-interactive hosts print what the TUI shows as notices.
fn mcp_hints(runtime: &RuntimeHandle, allow_mcp: bool) {
    let Some(hub) = runtime.mcp() else { return };
    for (name, file, summary) in hub.untrusted() {
        eprintln!(
            "[MCP] 未启动项目服务器 {name}（{}：{summary}）；确认可信后加 --trust-project-mcp",
            file.display()
        );
    }
    let (servers, _) = hub.status();
    if !allow_mcp
        && servers.iter().any(|s| {
            !matches!(
                s.status,
                mako_sdk::mcp::Status::Untrusted | mako_sdk::mcp::Status::Disabled
            )
        })
    {
        eprintln!("[MCP] 已配置 MCP 服务器，但未加 --allow-mcp，模型看不到这些工具");
    }
}

fn print_result(result: RunResult, json: bool) -> Result<()> {
    if json {
        println!(
            "{}",
            serde_json::to_string(
                &serde_json::json!({"text":result.text,"steps":result.steps,"usage":result.usage,"paused":result.paused,"goal":result.goal})
            )?
        );
    } else if !result.paused {
        println!("{}", result.text);
        eprintln!("[完成] {} 轮模型调用", result.steps);
        if let Some(goal) = &result.goal {
            eprintln!("{}", goal_summary(goal));
        }
    }
    // A goal run succeeds only when the goal was achieved.
    if let Some(goal) = &result.goal {
        anyhow::ensure!(
            goal.status == mako_runtime::GoalStatus::Complete,
            "目标未完成（{:?}）：{}",
            goal.status,
            goal.note.as_deref().unwrap_or("")
        );
    }
    // Scripts must not mistake an unfinished task for success.
    anyhow::ensure!(
        !result.paused,
        "已达到最大 {} 轮模型调用，任务未完成；会话如已指定则已保存，可用 --resume 继续",
        result.steps
    );
    Ok(())
}

async fn execute(cli: Cli, shutdown: &CancellationToken) -> Result<()> {
    let command = match cli.command {
        Some(command) => command,
        None => {
            #[cfg(feature = "tui")]
            {
                Commands::Tui {
                    options: RunOptions::parse_default(),
                    configure_key: false,
                    select_model: false,
                }
            }
            #[cfg(not(feature = "tui"))]
            {
                anyhow::bail!("此构建不含 TUI，请使用 run、chat 或 serve 子命令");
            }
        }
    };
    match command {
        Commands::Update(options) => update::run(options).await?,
        Commands::Init { path, user } => {
            let path = if user {
                let path = mako_sdk::config::user_config_path()
                    .context("找不到用户主目录，请设置 MAKO_HOME 或使用 --path")?;
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)
                        .with_context(|| format!("无法创建目录 {}", dir.display()))?;
                }
                path
            } else {
                path.unwrap_or_else(|| PathBuf::from("mako.toml"))
            };
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .context("无法创建配置（可能已存在）")?;
            file.write_all(CONFIG_TEMPLATE.as_bytes())?;
            println!("配置已生成：{}", path.display());
        }
        Commands::Providers {
            action: Some(action),
        } => providers::run(action, cli.config.as_deref(), shutdown).await?,
        Commands::Providers { action: None } => {
            let (config, source) = Config::resolve(cli.config.as_deref())?;
            match &source {
                Some(path) => println!("配置：{}（已合并内置厂商）", path.display()),
                None => println!("配置：内置（可用 mako providers add 添加供应商）"),
            }
            let defaults = Config::default();
            for (name, p) in &config.providers {
                let kind = if defaults.providers.contains_key(name) {
                    ""
                } else {
                    "  自定义"
                };
                println!(
                    "{name:16} {:9} {:20} {}  [{}]{kind}",
                    p.protocol.as_str(),
                    p.model,
                    p.base_url,
                    p.api_key_env
                );
            }
        }
        Commands::Run {
            options,
            images,
            goal,
            goal_turns,
            goal_tokens,
            mut prompt,
        } => {
            let mut config = Config::resolve(cli.config.as_deref())?.0;
            prepare_magpie(&mut config, &options).await?;
            let agent = build_agent(&config, &options, None)?;
            if prompt == "-" {
                prompt.clear();
                let mut stdin = tokio::io::stdin().take(1_000_001);
                tokio::select! {
                    _ = shutdown.cancelled() => return Err(Cancelled.into()),
                    read = stdin.read_to_string(&mut prompt) => { read?; },
                }
                ensure!(prompt.len() <= 1_000_000, "stdin 任务超过 1 MB");
            }
            let images = images
                .iter()
                .map(|path| mako_sdk::ImageRef::from_file(path))
                .collect::<Result<Vec<_>>>()?;
            let runtime = RuntimeHandle::new(agent);
            mcp_hints(&runtime, options.allow_mcp);
            hook_hints(&runtime);
            let result = if goal {
                let limits = mako_runtime::GoalLimits {
                    max_turns: goal_turns,
                    token_budget: goal_tokens,
                };
                match runtime.set_goal(&prompt, &limits) {
                    Ok(run_id) => wait_run(&runtime, run_id, shutdown).await,
                    Err(error) => Err(error),
                }
            } else {
                run_once_with_images(&runtime, &prompt, images, shutdown).await
            };
            runtime.shutdown().await;
            print_result(result?, options.json)?;
        }
        Commands::Chat { options } => {
            let mut config = Config::resolve(cli.config.as_deref())?.0;
            prepare_magpie(&mut config, &options).await?;
            let agent = build_agent(&config, &options, None)?;
            let runtime = RuntimeHandle::new(agent);
            mcp_hints(&runtime, options.allow_mcp);
            hook_hints(&runtime);
            eprintln!("输入任务；/exit 退出，/help 查看帮助。");
            let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
            let result: Result<()> = async { loop {
                eprint!("mako> ");
                std::io::stderr().flush()?;
                let line = tokio::select! {
                    _ = shutdown.cancelled() => return Err(Cancelled.into()),
                    line = lines.next_line() => line?,
                };
                let Some(line) = line else { break; };
                match line.trim() {
                    "/exit" | "/quit" => break,
                    "/help" => {
                        eprintln!(
                            "输入任务开始执行。权限由启动参数决定；/compact [重点] 压缩上下文；/plan [任务] 计划模式，/approve 批准执行；/team [任务] 团队模式（/team status、/team off）；/code 打开 Code Mode，/code off 关闭；/goal [--turns N] 目标 目标模式（/goal 查看、/goal resume 继续、/goal clear 清除）；/init 生成项目指令；/context 上下文占用；/retry 从当前状态继续上一任务；/exit 退出。多行任务请用 run - 从 stdin 读取。"
                        );
                        continue;
                    }
                    "/context" => {
                        let usage = runtime.context_usage()?;
                        eprintln!(
                            "上下文约 {}/{} token（{}%），{} 时自动压缩；system {}、工具定义 {}、用户 {}、助手 {}、工具结果 {}（估算）",
                            usage.estimated_tokens,
                            usage.max_tokens,
                            usage.percent(),
                            usage.compact_at,
                            usage.system_tokens,
                            usage.tool_definition_tokens,
                            usage.user_tokens,
                            usage.assistant_tokens,
                            usage.tool_result_tokens
                        );
                        continue;
                    }
                    "" => continue,
                    text if text == "/goal" || text.starts_with("/goal ") => {
                        use mako_runtime::GoalAction;
                        let started = match mako_runtime::parse_goal_command(&text["/goal".len()..]) {
                            Ok(GoalAction::Status) => {
                                match runtime.goal() {
                                    Some(goal) => eprintln!("{}", goal_summary(&goal)),
                                    None => eprintln!("当前没有目标。用法：/goal [--turns N] [--tokens N] 目标描述"),
                                }
                                continue;
                            }
                            Ok(GoalAction::Set { objective, limits }) => runtime.set_goal(&objective, &limits),
                            Ok(GoalAction::Resume { limits }) => runtime.resume_goal(&limits),
                            Ok(GoalAction::Pause) => Err(anyhow::anyhow!("chat 模式下按 Ctrl+C 中断运行中的目标")),
                            Ok(GoalAction::Clear) => {
                                match runtime.clear_goal() {
                                    Ok(_) => eprintln!("目标已清除"),
                                    Err(error) => eprintln!("错误：{error:#}"),
                                }
                                continue;
                            }
                            Err(error) => Err(error),
                        };
                        match started {
                            Ok(run_id) => match wait_run(&runtime, run_id, shutdown).await {
                                Ok(result) => {
                                    println!("{}", result.text);
                                    if let Some(goal) = &result.goal {
                                        eprintln!("{}", goal_summary(goal));
                                    }
                                }
                                Err(error) => return Err(error.context("请检查配置/预算后重启并恢复会话")),
                            },
                            Err(error) => eprintln!("错误：{error:#}"),
                        }
                        continue;
                    }
                    _ => {}
                }
                match run_once(&runtime, &line, shutdown).await {
                    Ok(result) if result.paused => eprintln!("{}", result.text.replace("输入框为空时按 Enter（或 /retry）", "输入 /retry ")),
                    Ok(result) => print_result(result, options.json)?,
                    Err(error) => return Err(error.context("请检查配置/预算后重启并恢复会话")),
                }
            }
            Ok(()) }.await;
            runtime.shutdown().await;
            result?;
        }
        #[cfg(feature = "tui")]
        Commands::Tui {
            options,
            configure_key,
            select_model,
        } => {
            ensure!(!options.json, "TUI 不使用 --json，请使用 serve");
            let config = Config::resolve(cli.config.as_deref())?.0;
            ui::launch(config, options, configure_key, select_model, shutdown).await?;
        }
        Commands::Serve {
            options,
            ask_permissions,
        } => {
            ensure!(!options.json, "serve 已使用 JSONL 协议，不需要 --json");
            let mut config = Config::resolve(cli.config.as_deref())?.0;
            prepare_magpie(&mut config, &options).await?;
            let agent = build_agent(&config, &options, None)?;
            let runtime = if ask_permissions {
                RuntimeHandle::new_interactive(agent)
            } else {
                RuntimeHandle::new(agent)
            };
            mcp_hints(&runtime, options.allow_mcp || ask_permissions);
            hook_hints(&runtime);
            let result = bridge::serve(&runtime, shutdown).await;
            runtime.shutdown().await;
            result?;
        }
    }
    Ok(())
}

async fn run_once(
    runtime: &RuntimeHandle,
    prompt: &str,
    shutdown: &CancellationToken,
) -> Result<RunResult> {
    run_once_with_images(runtime, prompt, Vec::new(), shutdown).await
}

async fn run_once_with_images(
    runtime: &RuntimeHandle,
    prompt: &str,
    images: Vec<mako_sdk::ImageRef>,
    shutdown: &CancellationToken,
) -> Result<RunResult> {
    // `/retry` in chat continues from the current state without a new message.
    let run_id = if prompt.trim() == "/retry" && images.is_empty() {
        runtime.continue_run()?
    } else {
        runtime.submit_with_images(prompt, images)?
    };
    wait_run(runtime, run_id, shutdown).await
}

fn goal_summary(goal: &mako_runtime::Goal) -> String {
    format!(
        "[目标 {:?}] 本次 {}/{} 轮，累计 {} 轮，{} token{}，{} 秒{}",
        goal.status,
        goal.turns,
        goal.max_turns,
        goal.total_turns,
        goal.tokens_used,
        goal.token_budget
            .map(|b| format!(" / {b}"))
            .unwrap_or_default(),
        goal.elapsed_secs,
        goal.note
            .as_deref()
            .map(|n| format!("：{n}"))
            .unwrap_or_default()
    )
}

/// The result of `run_id` if it has already ended.
fn finished(runtime: &RuntimeHandle, run_id: u64) -> Result<Option<RunResult>> {
    let snapshot = runtime.snapshot();
    if snapshot.run_id != run_id {
        return Ok(None);
    }
    match snapshot.status {
        RuntimeStatus::Completed => Ok(Some(snapshot.last_result.context("Runtime 缺少最终结果")?)),
        RuntimeStatus::Failed => anyhow::bail!("{}", snapshot.last_error.unwrap_or_default()),
        RuntimeStatus::Cancelled => Err(Cancelled.into()),
        RuntimeStatus::Closed => {
            anyhow::bail!("{}", snapshot.last_error.unwrap_or("Runtime 已关闭".into()))
        }
        _ => Ok(None),
    }
}

async fn wait_run(
    runtime: &RuntimeHandle,
    run_id: u64,
    shutdown: &CancellationToken,
) -> Result<RunResult> {
    // Subscribing after the start can miss early progress lines but never the
    // end: a run that already finished is read from the snapshot.
    let mut events = runtime.subscribe();
    if let Some(result) = finished(runtime, run_id)? {
        return Ok(result);
    }
    loop {
        let event = tokio::select! {
            _ = shutdown.cancelled() => { runtime.cancel(run_id); runtime.shutdown().await; return Err(Cancelled.into()); },
            event = events.recv() => event,
        };
        match event {
            Ok(event) => match event.event {
                RuntimeEvent::Progress {
                    event: ProgressEvent::ToolStarted { name, .. },
                } => eprintln!("[工具] {name}"),
                RuntimeEvent::Progress {
                    event: ProgressEvent::ToolFinished { result, .. },
                } if result["ok"] == false => eprintln!(
                    "[工具失败] {}",
                    result["error"].as_str().unwrap_or("unknown")
                ),
                RuntimeEvent::Progress {
                    event:
                        ProgressEvent::ModelRetry {
                            attempt,
                            max_attempts,
                            delay_secs,
                            error,
                        },
                } => eprintln!(
                    "[连接中断] {error}；{delay_secs} 秒后自动重试（{attempt}/{max_attempts}），本轮未执行任何工具"
                ),
                RuntimeEvent::Progress {
                    event: ProgressEvent::HookNotice { event, message },
                } => eprintln!("[hook {event}] {message}"),
                RuntimeEvent::Progress {
                    event: ProgressEvent::TodosUpdated { todos },
                } => {
                    let done = todos
                        .iter()
                        .filter(|t| t.status == mako_runtime::TodoStatus::Completed)
                        .count();
                    eprintln!("[待办 {done}/{}]", todos.len());
                    for todo in &todos {
                        let mark = match todo.status {
                            mako_runtime::TodoStatus::Pending => "[ ]",
                            mako_runtime::TodoStatus::InProgress => "[>]",
                            mako_runtime::TodoStatus::Completed => "[x]",
                        };
                        eprintln!("  {mark} {}", todo.content);
                    }
                }
                RuntimeEvent::Progress {
                    event: ProgressEvent::GoalUpdated { goal: Some(goal) },
                } => {
                    if goal.status == mako_runtime::GoalStatus::Active {
                        if goal.turns > 0 {
                            eprintln!("[目标] 第 {}/{} 轮", goal.turns, goal.max_turns);
                        }
                    } else {
                        eprintln!("[目标] {:?}", goal.status);
                    }
                }
                RuntimeEvent::Completed { result } => return Ok(result),
                RuntimeEvent::Failed { error } => anyhow::bail!("{error}"),
                RuntimeEvent::Cancelled => return Err(Cancelled.into()),
                _ => {}
            },
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                let snapshot = runtime.snapshot();
                match snapshot.status {
                    RuntimeStatus::Completed => {
                        return snapshot.last_result.context("Runtime 缺少最终结果");
                    }
                    RuntimeStatus::Failed => {
                        anyhow::bail!("{}", snapshot.last_error.unwrap_or_default())
                    }
                    RuntimeStatus::Cancelled => return Err(Cancelled.into()),
                    RuntimeStatus::Closed => {
                        anyhow::bail!("{}", snapshot.last_error.unwrap_or("Runtime 已关闭".into()))
                    }
                    _ => {}
                }
            }
            Err(_) => anyhow::bail!("Runtime 事件通道已关闭"),
        }
    }
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let shutdown = CancellationToken::new();
    let execution = execute(cli, &shutdown);
    tokio::pin!(execution);
    let result = tokio::select! {
        result = &mut execution => result,
        _ = tokio::signal::ctrl_c() => {
            shutdown.cancel();
            let _ = execution.await;
            std::process::exit(130);
        },
    };
    if let Err(error) = result {
        eprintln!("错误：{error:#}");
        std::process::exit(if error.downcast_ref::<Cancelled>().is_some() {
            130
        } else {
            1
        });
    }
}
