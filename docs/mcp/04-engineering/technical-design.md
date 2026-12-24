# MCP 支持：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-13 | 初版：MCP 工具客户端（stdio + Streamable HTTP，2026-07-28 与旧版握手双兼容）、MCP 权限与审批、项目配置信任、`/mcp` |

## 1. 结论

Mako 作为 MCP 客户端，连接用户配置的 MCP 服务器，把服务器提供的**工具**以 `mcp__服务器名__工具名` 的形式和内置工具一起交给模型。

- 传输：本地子进程（stdio）和远程 Streamable HTTP。
- 协议：优先使用最新的 2026-07-28（无状态）协议，服务器不支持时自动退回 2025-11-25 及更早的 `initialize` 握手协议。
- 权限：新增独立的 `mcp` 能力。交互模式下每次调用前审批（可选“本次会话允许”），非交互模式需要 `--allow-mcp`。
- 配置：用户自己的 TOML（`--config`）里的 `[mcp_servers.名称]` 自动启动；工作区里的 `.mcp.json` / `.mako/mcp.json` 要用户确认信任（`/mcp trust` 或 `--trust-project-mcp`）后才启动。
- 启动：后台并发连接，不阻塞 TUI 启动；每次任务开始前等连接完成（每台服务器有超时），保证第一轮模型调用就能看到工具。

## 2. 背景与问题

截至 0.6.0，Mako 的能力全部来自内置工具（读写文件、搜索、Shell）。用户想让 Agent 查 issue、读数据库、调内部 API，只能让模型拼 Shell 命令，既不可靠也难以审查。MCP 是目前各家编码 Agent（Claude Code、Codex 等）共同支持的扩展协议，生态里已有大量现成服务器。不支持 MCP，Mako 就用不上这个生态，这也是路线图 P3 的第一项。

## 3. 目标与非目标

**目标**

1. 能用上主流 MCP 服务器：本地 `npx`/`uvx` 启动的 stdio 服务器，以及带令牌的远程 HTTP 服务器。
2. 新旧服务器都能连：2026-07-28 改成了无状态协议，但大量已部署的服务器还是旧版握手协议。
3. 不降低安全底线：外部工具和 Shell 一样要经过审批；克隆来的仓库不能靠一个 `.mcp.json` 就在用户电脑上执行命令。
4. 可观察、可排错：`/mcp` 能看到每台服务器的状态、协议版本、工具列表和失败原因（含服务器最近的 stderr）。
5. 不影响没配置 MCP 的用户：没有服务器时没有任何额外开销和界面变化。

**非目标（本轮不做）**

- OAuth 登录：需要浏览器回调和令牌存储，先用静态 `headers` + 环境变量。
- resources、prompts、sampling、elicitation、roots 等工具以外的能力（理由见 4.4）。
- 工具列表变更通知（`list_changed` / `subscriptions/listen`）：用 `/mcp restart` 手动刷新。
- 已弃用的 HTTP+SSE 传输（2024-11-05）。
- 持久化的项目信任记录（理由见 4.7）。

## 4. 关键决策与理由

### 4.1 自己实现客户端，而不是引入官方 Rust SDK（rmcp）

| 方案 | 优点 | 缺点 |
|---|---|---|
| A. 引入 `rmcp` | 协议覆盖全，跟随官方更新 | 依赖 `reqwest 0.13`、`process-wrap 11`，而 Mako 用 `reqwest 0.12`，并为 MSRV 1.85 锁定了 `process-wrap =8.2.1`；会出现两套 HTTP/进程库，或者被迫升级打破 MSRV。还会带进 tracing、jiff 等十几个依赖 |
| **B. 自己实现工具子集（选用）** | 只需要 discover/initialize、tools/list、tools/call 三类请求，约 1,000 行；进程组/Job Object 清理、审批、输出上限都能复用现有代码 | 协议升级要自己跟进 |

选 B。Mako 只用工具这一个能力，协议面很小；而进程管理（Unix 进程组、Windows Job Object、超时与取消）恰恰是 Mako 已经为 `run_command` 打磨过的部分，直接复用比适配 SDK 的抽象更可靠。协议版本常量集中在 `mcp/client.rs`，以后升级只改一处。

### 4.2 协议版本：2026-07-28 优先，自动退回旧版握手

2026-07-28 去掉了 `initialize` 握手和会话：每个请求在 `_meta` 里自带协议版本、客户端信息和能力，服务器必须实现 `server/discover`。规范把同时支持新旧两代的客户端称为 dual-era，并给出了探测方法。

| 方案 | 问题 |
|---|---|
| 只支持 2026-07-28 | 大量现有服务器（各语言 SDK 的旧版本）连不上 |
| 只支持旧版握手 | 只支持新协议的服务器会直接拒绝 `initialize`，而且旧协议已在逐步淘汰 |
| **双兼容（选用）** | 实现多一条分支，但规范已给出确定的判定规则 |

判定规则完全按规范：

- **stdio**：先发 `server/discover`（带新版 `_meta`）。返回 `DiscoverResult` → 新协议；返回新协议特有的错误（`-32022` 版本不支持、`-32020` 头不匹配、`-32021` 缺能力）→ 是新服务器但版本不兼容，报错，不退回；其他任何错误或 5 秒无响应 → 旧服务器，改发 `initialize`。规范明确要求不能只认某一个错误码，因为旧服务器对未知请求的反应各不相同。
- 退回前如果旧服务器已经因为未知请求退出，就重新启动一次再握手。超时的探测请求**不发** `notifications/cancelled`，因为旧服务器要求 `initialize` 必须是第一条消息。
- **HTTP**：同样先发 `server/discover`；`2xx` 成功即新协议，`4xx` 时检查响应体是否是新协议错误，否则退回旧版 Streamable HTTP（`Mcp-Session-Id` 会话、`MCP-Protocol-Version` 头）。
- 旧版接受服务器协商出的 2025-11-25、2025-06-18、2025-03-26、2024-11-05，这几版的工具调用格式相同。

### 4.3 传输：stdio + Streamable HTTP

- **stdio** 覆盖绝大多数本地服务器。子进程放进独立进程组（Unix）或 Job Object（Windows），终止时连同 `npx → node` 这样的子孙进程一起结束；关闭时先关 stdin、等 2 秒、再强制终止，符合规范的关闭流程。Windows 上 `npx`、`uvx` 是 `.cmd` 包装脚本，按 `PATHEXT` 查找，用户不需要写 `cmd /c`。
- **Streamable HTTP** 覆盖远程服务器。新协议要求的 `Mcp-Method`、`Mcp-Name` 头，以及工具参数上 `x-mcp-header` 标注的 `Mcp-Param-*` 头都已实现（规范要求客户端**必须**支持），非 ASCII 值用 `=?base64?…?=` 编码；`x-mcp-header` 标注不合法的工具按规范排除并给出诊断。响应既支持 `application/json` 也支持 SSE 流。
- 不支持已弃用的 HTTP+SSE：配置 `type = "sse"` 会直接提示改用 Streamable HTTP 地址。
- URL 只允许 HTTPS 或本机 HTTP，和模型 `base_url` 的规则一致；URL 里不能带凭证，令牌放在 `headers` 中。

### 4.4 只接入工具

| 能力 | 本轮 | 理由 |
|---|---|---|
| tools | ✅ | 核心价值，模型直接可用 |
| resources | ❌ | 需要“选择资源附加到上下文”的界面，单独设计 |
| prompts | ❌ | 适合映射成斜杠命令，和 typed commands 重构一起做 |
| sampling / roots / logging | ❌ | 2026-07-28 已标记弃用 |
| elicitation | ❌ | 需要表单式交互界面 |

Mako 不声明任何客户端能力（`clientCapabilities: {}`），合规的服务器不会发来这些请求。旧服务器如果仍发请求（如 `roots/list`），Mako 立即回 `-32601`，而不是让服务器一直等。服务器返回需要交互输入的结果（`resultType: "input_required"`）时，工具调用失败并说明原因。

### 4.5 工具命名：`mcp__服务器__工具`

OpenAI 兼容接口要求函数名匹配 `^[a-zA-Z0-9_-]{1,64}$`。MCP 工具名允许 `.`、`/` 等字符，长度也没有限制。

- 服务器名限制为 1–32 位字母、数字、`-`、`_`，且不含 `__`，这样前缀可以无歧义地拆开。
- 工具名中的非法字符换成 `_`；只要发生了替换或截断，就追加原名的 6 位哈希，保证 `a.b` 和 `a/b` 不会撞名。
- 和 Claude Code 采用同样的前缀，用户在不同工具间迁移子代理的 `tools` 白名单时不用改名。
- 描述前加 `[MCP 服务器名]`，让模型知道工具来源；描述截断到 2,000 字符，参数 schema 超过 32 KiB 的工具跳过，避免一个服务器撑爆上下文。

### 4.6 权限：独立的 `mcp` 能力，按次审批

| 方案 | 问题 |
|---|---|
| 复用 `shell` 权限 | 用户授权“执行命令”时并不知道也授权了外部服务；反过来只想用 MCP 的人也被迫开放 Shell |
| 按工具的 `readOnlyHint` 自动放行只读工具 | 规范明确说注解来自服务器，**不可信**，不能作为安全决策依据 |
| **新增 `mcp` 能力（选用）** | 审批弹窗可以准确说明“由你配置的 MCP 服务器执行，可能作用于工作区以外” |

具体行为与写入、Shell 完全一致，复用现有审批状态机：

- 交互模式（TUI、`serve --ask-permissions`）：每次调用弹出审批，显示完整参数；“本次会话允许”对后续所有 MCP 调用生效，`/permissions reset`、`/new` 会撤销。
- 非交互模式（`run`、`chat`、`serve`）：需要 `--allow-mcp`，否则模型根本看不到 MCP 工具，强行调用也会被拒绝。
- 计划模式只允许只读工具，MCP 工具一律拦截（需要审批的工具都被拦截，这是已有规则）。
- 子代理默认工具不含 MCP；在 `tools` 里写出完整的 `mcp__…` 名称才可用，调用仍走父级审批。

本轮“会话允许”的粒度是全部 MCP 工具，没有细到单台服务器或单个工具。这是为了不改动现有 `Permissions` 的布尔模型；更细的粒度列入后续。

### 4.7 配置来源与信任

| 来源 | 谁写的 | 行为 |
|---|---|---|
| `--config` 指定的 TOML 中 `[mcp_servers.名称]` | 用户本人 | 自动启动 |
| 工作区 `.mako/mcp.json`、`.mcp.json` | 可能来自任何人的仓库 | **不启动**，等用户确认信任 |

`.mcp.json` 采用与 Claude Code 相同的 `{"mcpServers": {...}}` 格式，已有项目配置可以直接用。项目文件和用户配置同名时以用户配置为准，并给出诊断。

为什么项目配置必须先信任：stdio 服务器就是一条在用户电脑上执行的命令。如果打开一个刚克隆的仓库就自动运行 `.mcp.json` 里的命令，等于任何仓库都能在用户机器上执行任意代码。这与 Mako 现有原则一致：项目配置只提供上下文，不授予任何执行能力。

信任只在本次会话有效。原因是 Mako 目前没有用户级的状态目录（`~/.mako/config.toml` 只是用户自己写的配置，Mako 不往里写状态），而信任记录不能放在工作区里，因为工作区内容恰恰是不受信任的一方。等 Mako 有了用户级的状态目录，再按“工作区路径 + 配置文件指纹”持久化信任，文件内容一变就重新询问。

`${VAR}` 和 `${VAR:-默认值}` 会在连接时从环境变量展开，令牌不必写进配置文件。引用的变量未设置且没有默认值时，这台服务器直接报错，不会带着空令牌去请求。

### 4.8 启动时机：后台连接，任务开始前等待

| 方案 | 问题 |
|---|---|
| 启动时同步连接 | 一台慢服务器（`npx` 首次下载可能几十秒）会卡住整个 TUI 启动 |
| 完全异步，连上才出现工具 | 用户启动后马上输入任务，第一轮模型调用看不到工具，结果不稳定 |
| **后台并发连接 + 任务开始前等待（选用）** | 两头兼顾 |

`ToolExecutor` 增加了默认空实现的 `prepare()`，Runtime 在每次任务开始前调用。MCP 执行器在这里等所有“连接中”的服务器结束（成功或失败），等待可以被 Esc 取消。每台服务器的整个连接过程受 `startup_timeout_secs`（默认 30 秒）限制，失败只影响自己，其他服务器照常可用。TUI 在全部连接结束后给出一条提示（就绪的工具数，或失败的服务器名）。

### 4.9 健壮性

- **超时与取消**：单次调用受 `tool_timeout_secs`（默认 120 秒）限制；超时或用户取消任务时，stdio 会向服务器发送 `notifications/cancelled`，HTTP 直接断开连接（新协议规定断开即取消）。
- **服务器崩溃**：stdio 服务器退出后，下一次调用会自动重启并重试一次（规范建议客户端重启意外退出的服务器）。
- **资源上限**：单条消息 16 MiB、HTTP 响应 8 MiB、工具结果 32,000 字符（与 `run_command` 一致）、每台服务器 128 个工具、最多 16 台服务器、`tools/list` 最多翻 20 页。
- **排错信息**：保留每台服务器最近 20 行 stderr，连接失败时在 `/mcp` 中显示；stdout 上的非 JSON 行也会记入，便于发现把日志写到 stdout 的服务器。
- **退出清理**：`RuntimeHandle::shutdown` 关闭所有连接；Mako 被强制结束时，stdio 服务器会读到 stdin 结束而退出（规范要求服务器这样做），HTTP 旧版会话会尽力发送 `DELETE`。

### 4.10 工具结果转换

工具结果统一转成内置工具的格式（`{"ok": true, "result": "…"}` / `{"ok": false, "error": "…"}`），模型和界面都不需要区分来源。

- `text` 原样保留；嵌入资源取其文本；`resource_link` 显示名称和 URI。
- 图片、音频只给出类型和大小的占位说明：OpenAI 兼容接口的 tool 消息只能是文本，大部分国产模型也不接受图片输入。
- 没有文本内容但有 `structuredContent` 时，以 JSON 文本返回。
- `isError: true` 转为 `ok: false`，模型能看到服务器给出的错误信息。

## 5. 结构与数据流

```text
mako-sdk/src/mcp/
├── config.rs     ServerConfig（TOML 与 .mcp.json 共用）、校验、${VAR} 展开、项目文件发现
├── transport.rs  Stdio（进程组/Job Object、请求表、取消）、Http（JSON/SSE、会话、MCP 头）
├── client.rs     双版本协商：probe（server/discover）→ initialize 回退；tools/list、tools/call
└── mod.rs        McpHub（服务器状态、后台连接、重启、信任）、工具命名与转换、McpTools 执行器

启动：main.rs build_agent
  WorkspaceTools ──┐
  McpHub::new ─────┴→ McpTools（实现 ToolExecutor）→ Agent → RuntimeHandle（保存 McpHub 供 /mcp 使用）

一次调用：
  模型 tool_call mcp__fs__read
   → Agent：required_permission = Mcp → Approvals（弹窗 / 会话授权 / --allow-mcp）
   → McpTools::execute_approved → McpHub::call → Client::call_tool → Transport
   → render_result → {"ok":…} 写回会话
```

`ToolExecutor` 新增两个带默认实现的方法：`prepare()`（任务开始前等待）和 `mcp()`（向宿主暴露连接状态）。自定义执行器不需要改动。`Permissions` 新增 `mcp` 字段（`serde(default)`，旧会话和旧协议客户端兼容），`PermissionKind` 新增 `Mcp`，JSONL 协议中审批请求的 `permission` 可能出现 `"mcp"`。

## 6. 配置示例

用户配置（`mako --config ~/mako.toml tui`）：

```toml
[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]

[mcp_servers.github]
type = "http"
url = "https://api.githubcopilot.com/mcp/"
headers = { Authorization = "Bearer ${GITHUB_TOKEN}" }
tool_timeout_secs = 60
disabled_tools = ["delete_repository"]
```

项目配置（`.mcp.json`，需要 `/mcp trust`）：

```json
{"mcpServers": {"docs": {"command": "uvx", "args": ["my-docs-mcp"], "env": {"DOCS_ROOT": "./docs"}}}}
```

## 7. 测试与验证

| 层级 | 内容 |
|---|---|
| 单元测试（`mako-sdk`） | 配置校验与 `${VAR}` 展开、项目文件优先级、工具名规范化、`x-mcp-header` 校验、Base64 头编码（规范示例逐条对照）、SSE 分帧、结果转换、TOML 往返 |
| 集成测试（`mako-sdk/tests/mcp.rs`，Python 假服务器） | 新协议 stdio：分页、`_meta` 每次携带、错误结果、超时发送取消通知、崩溃后自动重启；旧协议 stdio 的三种探测反应（返回错误/不响应/直接退出）都能退回握手，并回应服务器的 `roots/list`；项目配置未信任时不启动；未授权时模型看不到工具；新旧两代 Streamable HTTP（MCP 头校验、`Mcp-Param` 中文值、SSE 响应、会话 ID、401 提示）；启动失败互不影响 |
| Runtime 集成测试（`mako-runtime/tests/mcp.rs`） | 提交后立即运行也能看到工具；审批请求的权限为 `mcp`；会话授权后第二次调用不再询问 |
| PTY 验收（`scripts/acceptance_mcp.py`，真实二进制） | 用户服务器自动连接、项目服务器提示信任、`/mcp` 状态、`/mcp trust`、审批弹窗、会话授权、旧协议握手 |
| 真实服务器（`#[ignore]`，手动运行） | 官方 `@modelcontextprotocol/server-filesystem`（npx，走旧版握手 2025-11-25，14 个工具，读文件成功）；官方 Python SDK `mcp` 2.3.0 的服务器，stdio 与 Streamable HTTP 都协商到 2026-07-28 并成功调用。命令见 `mako-sdk/tests/mcp.rs` 中 `real_` 开头的测试 |
| 交叉编译 | `cargo check --target x86_64-pc-windows-gnu --workspace --tests` 通过（Windows 专用的 Job Object 与 `PATHEXT` 代码路径） |

## 8. 风险与后续

1. **OAuth**：很多托管 MCP 服务器要求 OAuth，目前只能手动配置令牌。后续实现授权码流程，令牌存系统钥匙串（复用 API Key 的存储）。
2. **持久化信任**：等有用户级状态目录后实现（见 4.7）。
3. **更细的会话授权**：按服务器或按工具允许。
4. **工具数量与上下文**：工具定义会计入上下文（`/context` 的“工具定义”一项可见）。服务器很多时考虑按需加载工具（tool search）。
5. **列表变更通知、resources、prompts**：见 4.4，按需推进。
6. **协议演进**：MCP 仍在快速变化，版本常量和探测逻辑集中在 `client.rs`。
