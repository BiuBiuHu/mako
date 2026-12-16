use anyhow::{Context, Result, bail};
use mako_runtime::RuntimeHandle;

pub const NAMES: &[&str] = &[
    "/help",
    "/model",
    "/key",
    "/status",
    "/new",
    "/resume",
    "/undo",
    "/compact",
    "/image",
    "/context",
    "/plan",
    "/team",
    "/code",
    "/goal",
    "/init",
    "/approve",
    "/history",
    "/search",
    "/copy",
    "/export",
    "/tools",
    "/permissions",
    "/project",
    "/skills",
    "/rules",
    "/agents",
    "/skill",
    "/agent",
    "/mcp",
    "/hooks",
    "/reload",
    "/theme",
    "/suggest",
    "/retry",
];
pub fn help() -> String {
    "# 命令与快捷键\n\n/model · F2　选择厂商/模型\n/key · F3　保存 API Key；系统钥匙串授权使用 Mac 登录密码\n/status　当前项目、模型和权限\n/new　新会话，保留已有会话文件，重置交互授权\n/resume　选择当前项目的历史会话（先用 F2 选择相同模型）\n/undo　撤销本会话最近一次文件写入或编辑\n/compact [重点]　压缩上下文，可指定摘要重点\n/context　查看上下文占用明细\n/image PATH　附加图片（也可拖入图片文件、粘贴图片路径，或 Ctrl+V / Alt+V 粘贴剪贴板截图）；空输入框按 Backspace 删除最后一张\n/plan [任务]　进入计划模式（只读，先出计划）；/plan off 退出\n/approve [补充]　批准计划并开始执行\n/team [任务]　开启团队模式：模型可创建最多 4 个并行队友分工完成；/team status 查看成员和任务，/team off 关闭并解散\n/code　打开 Code Mode（模型写 JavaScript 批量调用工具和 MCP，写操作仍逐次审批）；/code off 关闭\n/goal [--turns N] [--tokens N] 目标　目标模式：自主多轮推进，直到达成、受阻或预算用完\n/goal　查看目标；/goal pause 本轮结束后暂停；/goal resume 继续；/goal clear 清除\n/init [重点]　分析项目并生成/改进 AGENTS.md（写入前审批）\n/history　显示本会话历史\n/search TEXT　搜索对话\n/copy　复制最后一条回答到剪贴板（终端需支持 OSC 52）\n/export PATH.md　导出到工作区新文件\n/tools · F4　切换工具侧栏；F5 完整工具详情\nCtrl+O　展开/收起对话中的工具调用详情（默认折叠为一行）\nF6　选择模式：释放鼠标给终端，拖选即可复制，滚轮仍滚动对话；再按 F6 返回\n/permissions　查看权限；/permissions reset 撤销会话授权\n/project　项目指令与配置来源、诊断\n/skills · /rules · /agents　项目工作流目录\n/skill NAME TASK　显式使用技能\n/agent NAME TASK　运行项目子代理\n/mcp　MCP 服务器与工具状态；/mcp trust 启动项目 .mcp.json 中的服务器（仅本次会话）；/mcp restart [名称] 重连\n/reload　重新读取项目配置\n/theme　切换终端/浅色主题\n/hooks　查看 hooks（工具调用前后、提交消息、结束前等自动运行的命令）；/hooks trust 启用项目 .mako/settings.json 中的 hooks（仅本次会话）\n/suggest [on|off]　下一句建议：每轮结束后让模型预测你可能要输入的话，灰字显示，Tab / → 采用（每次多一次模型请求，默认关闭）\n/retry　从当前状态继续上一任务（不重发消息）；达到轮数上限暂停后，空输入按 Enter 也可继续\n\nEnter 发送 · Shift+Enter / Ctrl+J / Alt+Enter / 行尾 \\ 后按 Enter 换行 · Ctrl+U 清空\n（Shift+Enter 需终端支持 kitty 键盘协议，如 kitty、Ghostty、WezTerm、iTerm2；其他终端用 Ctrl+J 或 \\+Enter；设 MAKO_DISABLE_KITTY_KEYBOARD=1 可关闭该协议）\n↑↓ 多行编辑/单行历史 · Ctrl+Z 撤销 · Ctrl+R 重做\nPgUp/PgDn/滚轮 阅读 · Ctrl+End 返回最新\nEsc / Ctrl+C 取消运行（保留已输出内容）；空闲时 Ctrl+C 清空草稿 · Ctrl+Q 退出（运行中需按两次）\n审批：1/2/3 选择（默认允许本次），Enter 确认，Esc 拒绝\n".into()
}
/// Read-only commands that also work while a task is running.
pub fn allowed_while_running(text: &str) -> bool {
    let (command, args) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
    matches!(
        command,
        "/help"
            | "/status"
            | "/context"
            | "/tools"
            | "/theme"
            | "/suggest"
            | "/search"
            | "/copy"
            | "/image"
            | "/model"
            | "/key"
    ) || (matches!(command, "/permissions" | "/mcp" | "/hooks") && args.trim().is_empty())
        || (command == "/team" && args.trim() == "status")
        || (command == "/goal" && matches!(args.trim(), "" | "status" | "pause"))
}

pub async fn execute(runtime: &RuntimeHandle, prompt: &str) -> Result<String> {
    let (command, args) = prompt.trim().split_once(' ').unwrap_or((prompt.trim(), ""));
    match command {
        "/help" => Ok(help()),
        "/status" => {
            let s = runtime.snapshot();
            Ok(format!(
                "工作区：{}\n模型：{}/{}\n状态：{:?} · {}\n下一句建议：{}\n写入：{}；Shell：{}；MCP：{}；联网：{}\n联网搜索：{}\n凭证来源：{}\nAPI：{}\n系统钥匙串弹窗需要 Mac 登录密码，API Key 仍在凭证设置页输入。",
                s.workspace.display(),
                s.provider,
                s.model,
                s.status,
                s.phase,
                if s.prompt_suggestions {
                    "开（/suggest off 关闭）"
                } else {
                    "关（/suggest on 开启）"
                },
                s.permissions.write,
                s.permissions.shell,
                s.permissions.mcp,
                s.permissions.web,
                runtime
                    .web_search_status()
                    .map_or_else(|| "当前宿主未启用".into(), |s| s.describe()),
                s.credential_source,
                s.endpoint
            ))
        }
        "/suggest" => {
            let enabled = match args.trim() {
                "" => runtime.snapshot().prompt_suggestions,
                "on" => true,
                "off" => false,
                _ => bail!("用法：/suggest [on|off]"),
            };
            runtime.set_prompt_suggestions(enabled);
            Ok(if enabled {
                "下一句建议：已开启（本次运行）。\n\n每轮回答结束后，Mako 会用当前模型额外发一次短请求，预测你接下来可能输入的话，灰字显示在输入框里：Tab 或 → 采用（不会直接发送），直接输入或 Esc 忽略。\n\n这次请求复用对话的提示缓存，命中时主要是缓存读取和几十个输出 token；每次的用量记在工具侧栏（F4）。计划模式、目标模式和暂停的任务不出建议。\n\n长期开启：配置文件写 prompt_suggestions = true，或设置环境变量 MAKO_PROMPT_SUGGESTIONS=1。/suggest off 关闭。"
            } else {
                "下一句建议：已关闭。/suggest on 开启（每轮多一次模型请求）。"
            }
            .into())
        }
        "/reload" => {
            runtime.reload_project()?;
            Ok("项目配置已重新加载。使用 /project 查看来源和诊断。".into())
        }
        "/permissions" => {
            if args == "reset" {
                runtime.revoke_permissions()?;
            }
            let s = runtime.snapshot();
            Ok(format!(
                "写入：{}\nShell：{}\nMCP 工具：{}\n联网（web_fetch / web_search）：{}\n交互审批：{}\n/permissions reset 撤销当前会话预授权；需先完成或取消运行。\nShell 是当前用户完整命令能力。项目 rules/skills 不授予任何权限。",
                s.permissions.write,
                s.permissions.shell,
                s.permissions.mcp,
                s.permissions.web,
                s.approvals_enabled
            ))
        }
        "/history" => Ok(runtime
            .transcript()?
            .iter()
            .map(|e| format!("### {}\n\n{}", e.role, e.content))
            .collect::<Vec<_>>()
            .join("\n\n")),
        "/export" => {
            if args.trim().is_empty() {
                bail!("用法：/export relative/path.md");
            }
            runtime.export_history(args.trim()).await?;
            Ok(format!("已导出：{args}"))
        }
        "/project" | "/skills" | "/rules" | "/agents" => {
            let p = runtime.project()?;
            let mut lines = vec![format!("工作区：{}", p.root.display())];
            if command == "/project" {
                lines.push(
                    "指令文件（同目录：override → AGENTS.md → agent.md → AGENT.md → CLAUDE.md）："
                        .into(),
                );
                for i in &p.instructions {
                    lines.push(format!("- {} · scope={:?}", i.path.display(), i.scope));
                }
            }
            let items = match command {
                "/skills" => p.skills.values().collect::<Vec<_>>(),
                "/agents" => p.agents.values().collect(),
                "/rules" => p.rules.iter().collect(),
                _ => p
                    .skills
                    .values()
                    .chain(p.agents.values())
                    .chain(p.rules.iter())
                    .collect(),
            };
            for item in items {
                lines.push(format!(
                    "- {} · {}\n  source={} paths={:?} tools={:?}",
                    item.name,
                    item.description,
                    item.path.display(),
                    item.scope,
                    item.tools
                ));
            }
            if lines.len() == 1 {
                lines.push("此目录暂无配置。原生入口：.mako/{skills,rules,agents}；兼容 .agents / .claude。".into());
            }
            if !p.warnings.is_empty() {
                lines.push("诊断：".into());
                lines.extend(p.warnings);
            }
            Ok(lines.join("\n"))
        }
        "/skill" => {
            let (name, task) = args
                .split_once(' ')
                .context("用法：/skill NAME TASK；/skills 查看列表")?;
            let project = runtime.project()?;
            anyhow::ensure!(project.skills.contains_key(name), "找不到 skill：{name}");
            runtime.submit(format!("/skill {name} {task}"))?;
            Ok(format!("已启动 skill：{name}"))
        }
        "/mcp" => {
            let hub = runtime.mcp().context("当前宿主未启用 MCP")?;
            let mut lines = Vec::new();
            match args.split_whitespace().collect::<Vec<_>>().as_slice() {
                [] => {}
                ["trust"] => {
                    let names = hub.trust_project();
                    anyhow::ensure!(!names.is_empty(), "没有等待信任的项目 MCP 服务器");
                    lines.push(format!(
                        "已信任并开始连接：{}（仅本次会话有效）",
                        names.join("、")
                    ));
                }
                ["restart"] => {
                    let names = hub.restart(None)?;
                    lines.push(format!("正在重连：{}", names.join("、")));
                }
                ["restart", name] => {
                    hub.restart(Some(name))?;
                    lines.push(format!("正在重连：{name}"));
                }
                _ => bail!("用法：/mcp、/mcp trust、/mcp restart [名称]"),
            }
            lines.push(mcp_text(&hub));
            Ok(lines.join("\n\n"))
        }
        "/hooks" => {
            let hooks = runtime.hooks();
            let mut lines = Vec::new();
            match args.trim() {
                "" => {}
                "trust" => {
                    anyhow::ensure!(!hooks.untrusted().is_empty(), "没有等待信任的项目 hooks");
                    let count = hooks.trust_project();
                    lines.push(format!("已启用 {count} 个项目 hooks（仅本次会话有效；/new 或配置文件改动后需要重新信任）"));
                }
                _ => bail!("用法：/hooks、/hooks trust"),
            }
            lines.push(hooks_text(&hooks));
            Ok(lines.join("\n\n"))
        }
        "/compact" => {
            runtime.submit(prompt)?;
            Ok("正在压缩上下文…".into())
        }
        "/context" => Ok(context_text(&runtime.context_usage()?)),
        "/init" => {
            runtime.submit(prompt)?;
            Ok("正在分析项目并生成指令文件，写入前会请求审批…".into())
        }
        "/team" if args.trim() == "status" => {
            let s = runtime.snapshot();
            Ok(match (&s.team, s.team_mode) {
                (Some(team), true) => team.describe(),
                (None, true) => "团队模式已开启，还没有队友。".into(),
                _ => "团队模式未开启。输入 /team 开启。".into(),
            })
        }
        "/team" => {
            runtime.submit(prompt)?;
            Ok(match args.trim() {
                "" => "正在开启团队模式…".into(),
                "off" => "正在关闭团队模式…".into(),
                _ => "团队模式：lead 正在规划分工…".into(),
            })
        }
        "/code" => {
            anyhow::ensure!(
                matches!(args.trim(), "" | "on" | "off"),
                "用法：/code 打开 Code Mode，/code off 关闭"
            );
            runtime.submit(prompt)?;
            Ok(if args.trim() == "off" {
                "正在关闭 Code Mode…".into()
            } else {
                "正在打开 Code Mode…".into()
            })
        }
        "/plan" | "/approve" => {
            runtime.submit(prompt)?;
            Ok(if command == "/approve" {
                "已批准计划，开始执行…".into()
            } else if args.trim() == "off" {
                "正在退出计划模式…".into()
            } else {
                "计划模式：只读分析，完成后给出计划。".into()
            })
        }
        "/goal" => goal_command(runtime, args),
        "/agent" => {
            let (name, _) = args
                .split_once(' ')
                .context("用法：/agent NAME TASK；/agents 查看列表")?;
            anyhow::ensure!(
                runtime.project()?.agents.contains_key(name),
                "找不到 subagent：{name}"
            );
            runtime.submit(prompt)?;
            Ok(format!("已启动 subagent：{name}"))
        }
        _ => bail!("未知本地命令：{command}；输入 / 或 F1 查看，不会将命令发送给模型"),
    }
}

fn goal_command(runtime: &RuntimeHandle, args: &str) -> Result<String> {
    use mako_runtime::GoalAction;
    match mako_runtime::parse_goal_command(args)? {
        GoalAction::Status => Ok(match runtime.goal() {
            Some(goal) => goal_text(&goal),
            None => "当前没有目标。\n\n用法：/goal [--turns N] [--tokens N] 目标描述\n写清楚可验证的完成状态，例如：“tests/auth 下所有测试通过，cargo clippy 无警告”。".into(),
        }),
        GoalAction::Set { objective, limits } => {
            runtime.set_goal(&objective, &limits)?;
            Ok(format!(
                "目标已设置，开始自主执行（最多 {} 轮{}）。Esc 立即中断，/goal pause 本轮结束后暂停，/goal 查看进度。",
                limits.max_turns.unwrap_or(mako_runtime::agent::DEFAULT_MAX_TURNS),
                limits
                    .token_budget
                    .map(|t| format!("，token 预算 {t}"))
                    .unwrap_or_default()
            ))
        }
        GoalAction::Resume { limits } => {
            runtime.resume_goal(&limits)?;
            Ok("继续推进目标…".into())
        }
        GoalAction::Pause => runtime.pause_goal(),
        GoalAction::Clear => Ok(match runtime.clear_goal()? {
            Some(goal) => format!("目标已清除：{}", goal.objective),
            None => "当前没有目标。".into(),
        }),
    }
}

pub(crate) fn goal_status_label(status: mako_runtime::GoalStatus) -> &'static str {
    use mako_runtime::GoalStatus;
    match status {
        GoalStatus::Active => "进行中",
        GoalStatus::Paused => "已暂停",
        GoalStatus::Complete => "已完成",
        GoalStatus::Blocked => "受阻",
        GoalStatus::BudgetLimited => "预算用尽",
    }
}

pub(crate) fn goal_text(goal: &mako_runtime::Goal) -> String {
    let mut text = format!(
        "# 目标\n\n{}\n\n状态：{}\n本次运行：第 {}/{} 轮（累计 {} 轮）\ntoken：{}{}\n用时：{} 秒\n",
        goal.objective,
        goal_status_label(goal.status),
        goal.turns,
        goal.max_turns,
        goal.total_turns,
        goal.tokens_used,
        goal.token_budget
            .map(|b| format!(" / {b}"))
            .unwrap_or_default(),
        goal.elapsed_secs
    );
    if let Some(note) = &goal.note {
        text.push_str(&format!("说明：{note}\n"));
    }
    text.push_str(match goal.status {
        mako_runtime::GoalStatus::Active => "\n/goal pause 本轮结束后暂停；Esc 立即中断。",
        mako_runtime::GoalStatus::Complete => "\n/goal 新目标 开始下一个目标；/goal clear 清除。",
        _ => "\n/goal resume [--turns N] [--tokens N] 继续；/goal clear 清除。",
    });
    text
}

pub(crate) fn hooks_text(hooks: &mako_sdk::Hooks) -> String {
    let entries = hooks.entries();
    let mut text = String::from("# Hooks");
    if entries.is_empty() {
        text.push_str("\n\n未配置。用户配置：--config 指定的 TOML 中 [[hooks.事件]]；项目配置：.mako/settings.json 或 .mako/settings.local.json 的 \"hooks\"。格式与 Claude Code 相同，见 docs/hooks。");
    }
    for event in mako_sdk::HookEvent::ALL {
        let matching: Vec<_> = entries.iter().filter(|e| e.event == event).collect();
        if matching.is_empty() {
            continue;
        }
        text.push_str(&format!("\n\n## {event}"));
        for entry in matching {
            let state = if entry.active {
                ""
            } else {
                " · 未信任（/hooks trust 启用）"
            };
            text.push_str(&format!(
                "\n- matcher={} · `{}` · {} 秒 · {}{state}",
                entry
                    .matcher
                    .as_deref()
                    .filter(|m| !m.is_empty())
                    .unwrap_or("*"),
                entry.command,
                entry.timeout_secs,
                entry.source,
            ));
        }
    }
    let warnings = hooks.warnings();
    if !warnings.is_empty() {
        text.push_str("\n\n诊断：\n");
        text.push_str(&warnings.join("\n"));
    }
    text.push_str("\n\nhooks 以当前用户身份在工作区运行 shell 命令：退出码 2 阻止操作，其他非 0 只提示；项目 hooks 需要信任才会运行。");
    text
}

pub(crate) fn mcp_text(hub: &mako_sdk::McpHub) -> String {
    use mako_sdk::mcp::Status;
    let (servers, warnings) = hub.status();
    let mut text = String::from("# MCP 服务器\n");
    if servers.is_empty() {
        text.push_str("\n未配置。用户配置：--config 指定的 TOML 中 [mcp_servers.名称]；项目配置：.mcp.json 或 .mako/mcp.json。\n");
    }
    for server in &servers {
        let state = match &server.status {
            Status::Ready => format!("已连接 · {} 个工具", server.tools.len()),
            Status::Connecting => "连接中…".into(),
            Status::Disabled => "已禁用（enabled = false）".into(),
            Status::Untrusted => {
                "未信任：项目配置会在本机执行命令，确认可信后输入 /mcp trust".into()
            }
            Status::Failed(error) => format!("失败：{error}"),
        };
        text.push_str(&format!(
            "\n## {}\n\n状态：{state}\n来源：{}\n启动：{}\n",
            server.name, server.source, server.summary
        ));
        if let (Some(protocol), server_info) = (&server.protocol, &server.server) {
            text.push_str(&format!(
                "协议：{protocol}{}\n",
                server_info
                    .as_ref()
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default()
            ));
        }
        if !server.tools.is_empty() {
            text.push_str(&format!("工具：{}\n", server.tools.join("、")));
        }
        if matches!(server.status, Status::Failed(_)) && !server.log.is_empty() {
            text.push_str("最近输出：\n");
            for line in &server.log {
                text.push_str(&format!("  {line}\n"));
            }
        }
    }
    if !warnings.is_empty() {
        text.push_str("\n## 诊断\n\n");
        for warning in warnings {
            text.push_str(&format!("- {warning}\n"));
        }
    }
    text.push_str("\nMCP 工具调用前会请求审批（非交互模式用 --allow-mcp）。");
    text
}

/// The `/context` section on provider prompt caching. See docs/cache-hit-rate.
pub(crate) fn cache_text(cache: &mako_runtime::CacheStats) -> String {
    let mut text = String::from("\n## 提示词缓存\n\n");
    let Some(percent) = cache.session_percent() else {
        text.push_str("厂商尚未报告缓存命中（部分厂商或模型不返回缓存字段）。\n");
        return text;
    };
    match cache.last {
        Some(last) => {
            text.push_str(&format!(
                "上次请求　命中 {} / {} token（{}%）",
                last.cached_tokens,
                last.prompt_tokens,
                last.hit_percent()
            ));
            if last.cache_write_tokens > 0 {
                text.push_str(&format!("，新写入缓存 {}", last.cache_write_tokens));
            }
            text.push('\n');
        }
        None => text.push_str("上次请求　厂商未报告缓存字段\n"),
    }
    text.push_str(&format!(
        "本会话累计　命中 {} / {} token（{percent}%），{} 次请求\n",
        cache.cached_tokens, cache.prompt_tokens, cache.requests
    ));
    if cache.cache_write_tokens > 0 {
        text.push_str(&format!("累计写入缓存　{}\n", cache.cache_write_tokens));
    }
    text
}

pub(crate) fn context_text(usage: &mako_runtime::ContextUsage) -> String {
    let mut text = format!(
        "# 上下文占用\n\n当前约 {} / {} token（{}%），达到 {} 时自动压缩（还差约 {}）。\n",
        usage.estimated_tokens,
        usage.max_tokens,
        usage.percent(),
        usage.compact_at,
        usage.compact_at.saturating_sub(usage.estimated_tokens)
    );
    match usage.provider_prompt_tokens {
        Some(tokens) => text.push_str(&format!("厂商上次报告的 prompt token：{tokens}\n")),
        None => text.push_str("厂商尚未报告 token 数，以下均为估算（字节 ÷ 3）。\n"),
    }
    text.push_str(&format!(
        "\n## 分项（估算）\n\nsystem 提示　{}\n工具定义　{}\n用户消息　{}\n助手消息　{}\n工具结果　{}\n消息条数　{}\n",
        usage.system_tokens,
        usage.tool_definition_tokens,
        usage.user_tokens,
        usage.assistant_tokens,
        usage.tool_result_tokens,
        usage.messages
    ));
    text.push_str(&cache_text(&usage.cache));
    if !usage.largest_tool_results.is_empty() {
        text.push_str("\n## 最大的工具结果\n\n");
        for item in &usage.largest_tool_results {
            text.push_str(&format!(
                "{}　{}　{}\n",
                item.tokens, item.name, item.summary
            ));
        }
    }
    text.push_str("\n/compact [重点] 立即压缩；/new 开始新会话。");
    text
}
