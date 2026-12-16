# MCP 服务器

Mako 可以连接 [MCP](https://modelcontextprotocol.io) 服务器，把服务器提供的工具交给模型使用，例如查 issue、读数据库、调内部 API。工具在模型那里的名字是 `mcp__服务器名__工具名`。设计取舍见[技术方案](mcp/04-engineering/technical-design.md)。

## 配置

### 用户配置（自动启动）

写在用户配置 `~/.mako/config.toml`（`mako init --user` 生成）或 `--config` 指定的 TOML 里：

```toml
# 本地服务器：Mako 启动这条命令，通过 stdin/stdout 通信
[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
env = { LOG_LEVEL = "warn" }      # 可选，追加到继承的环境变量
cwd = "tools"                     # 可选，工作区内相对路径，默认工作区根目录

# 远程服务器：Streamable HTTP
[mcp_servers.github]
type = "http"
url = "https://api.githubcopilot.com/mcp/"
headers = { Authorization = "Bearer ${GITHUB_TOKEN}" }

# 通用选项
# enabled = false                 # 暂时停用
# startup_timeout_secs = 30       # 连接（含 npx 下载）超时
# tool_timeout_secs = 120         # 单次工具调用超时
# disabled_tools = ["delete_repository"]  # 不交给模型的工具（原始工具名）
```

`${VAR}` 和 `${VAR:-默认值}` 在连接时从环境变量展开，令牌不用写进文件。变量未设置又没有默认值时，这台服务器会报错而不会带空令牌请求。

服务器名只能用字母、数字、`-`、`_`（1–32 位，不含连续下划线）。最多 16 台服务器。

### 项目配置（需要信任）

工作区里的 `.mako/mcp.json` 或 `.mcp.json`，格式与 Claude Code 相同：

```json
{
  "mcpServers": {
    "docs": { "command": "uvx", "args": ["my-docs-mcp"] },
    "api":  { "type": "http", "url": "https://mcp.example.com/mcp", "headers": { "Authorization": "Bearer ${API_TOKEN}" } }
  }
}
```

项目配置里的命令会在你的电脑上执行，所以 Mako **不会自动启动**它们。TUI 启动时会列出这些服务器，确认可信后输入 `/mcp trust` 启动，只在本次会话有效。新建或恢复会话后，需要重新确认项目服务器。非交互模式用 `--trust-project-mcp`。和用户配置同名时以用户配置为准。

## 使用

- TUI：`/mcp` 查看每台服务器的状态、协议版本、工具和失败原因；`/mcp trust` 启动项目服务器；`/mcp restart [名称]` 重连（服务器更新了工具列表时用）。
- 每次调用 MCP 工具前都会弹出审批，显示完整参数。选“本次会话允许”后，本次会话的 MCP 调用不再询问；`/permissions reset` 或 `/new` 会撤销。
- 计划模式下 MCP 工具一律不可用（内置联网工具 `web_search`/`web_fetch` 除外，见 [web-search.md](web-search.md)）。
- 子代理默认不能用 MCP 工具，需要在 `tools` 里写完整名称，例如 `tools: [Read, Grep, mcp__github__search_issues]`。
- 非交互模式（`run`、`chat`、`serve`）需要 `--allow-mcp`，否则模型看不到 MCP 工具：

```sh
mako --config ~/mako.toml run --allow-mcp "列出 github 上我最近的 issue"
```

服务器在后台连接，不会拖慢启动；任务开始时会等连接完成，所以第一个任务就能用上工具。

## 支持范围

- 协议：MCP 2026-07-28；旧服务器自动退回 2025-11-25 及更早的握手协议。
- 传输：stdio、Streamable HTTP。已弃用的 HTTP+SSE（`type = "sse"`）不支持，请换成服务器的 Streamable HTTP 地址。
- 只支持工具（tools）。resources、prompts、sampling、elicitation 暂不支持。
- 认证：只支持在 `headers` 中配置令牌，暂不支持 OAuth 登录。
- 工具返回的图片、音频不会交给模型，只显示一条占位说明。
- Windows 上可以直接写 `npx`、`uvx`，Mako 会按 `PATHEXT` 找到 `.cmd` 文件。

## 排错

- 连接失败时，`/mcp` 会显示原因和服务器最近的 stderr 输出。
- `HTTP 401/403`：检查 `headers` 里的令牌和对应环境变量。
- `N 秒内未完成连接`：首次 `npx -y` 需要下载，可调大 `startup_timeout_secs`。
- 服务器进程意外退出后，下一次调用会自动重启一次。
