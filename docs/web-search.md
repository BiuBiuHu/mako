# 联网搜索与网页读取

模型的知识有截止时间。查新版 API、陌生的报错信息、依赖的最新文档时，Mako 可以自己上网：

- `web_search`：调用你配置的搜索 API（博查、Tavily 或 Brave），返回标题、链接和摘要。
- `web_fetch`：读取一个网页，去掉导航、脚本等页面框架，转成 Markdown 交给模型。长页面分段读取。

两个工具都属于新的 **联网** 权限，和写文件、Shell、MCP 一样要经过审批。设计取舍见[技术方案](web-search/04-engineering/technical-design.md)。

## 工作原理

搜索和读网页是分开的两步，因为搜索结果只有几句摘要，真正有用的内容在网页里：

```text
你：tokio 的 JoinSet 现在怎么限制并发？
模型 → web_search("tokio JoinSet concurrency limit")   搜索词发给搜索服务
     ← 5 条标题、链接、摘要
模型 → web_fetch("https://docs.rs/tokio/…")            Mako 在本机直接下载
     ← 网页正文，已转成 Markdown
模型 → 综合回答，附上链接
```

- **搜索**由你选择的服务商完成，需要它的 Key，按次计费。
- **读网页**由 Mako 在你的电脑上下载和转换，不经过第三方，也不需要 Key。
- 网页里的导航、脚本、广告会先去掉。HTML 里大部分不是正文，直接交给模型既贵又干扰判断。
- 长网页每次给 20,000 个字符，模型觉得不够再读下一段。同一个网页 15 分钟内不会重复下载。
- 读到的内容会留在对话里，占用[上下文](concepts/context.md)。查很多资料时，可以交给[子代理](project-customization.md#subagents)。

## 快速开始

`web_fetch` 不需要任何配置。`web_search` 需要一个搜索 API Key，设置对应的环境变量即可，Mako 启动时自动识别：

| 搜索服务 | 环境变量 | 申请地址 | 适合 |
|---|---|---|---|
| 博查 Bocha | `BOCHA_API_KEY` | <https://open.bochaai.com> | 国内网络、中文内容 |
| Tavily | `TAVILY_API_KEY` | <https://tavily.com> | 英文技术内容，有免费额度 |
| Brave Search | `BRAVE_SEARCH_API_KEY` | <https://brave.com/search/api> | 独立索引，英文内容 |

```sh
export BOCHA_API_KEY=sk-...      # Windows PowerShell: $env:BOCHA_API_KEY="sk-..."
mako
```

同时设置了多个时，按上表顺序选第一个。在 TUI 里输入 `/status` 可以看到当前用的是哪个搜索服务、Key 来自哪个变量；没有配置时那一行会提示要设置哪个变量。没有 Key 时模型看不到 `web_search`，但仍然可以用 `web_fetch` 读你给的链接。

启动后可以这样确认：

```text
搜索一下 Rust 最新的稳定版本，给出官方来源
```

审批窗口会依次显示搜索词和网址。回答里应当带有链接。

## 用得更好

| 做法 | 原因 |
|---|---|
| 说明“去查一下”“给出官方链接” | 模型常常以为自己知道，不主动去查 |
| 已经有文档地址就直接贴 | 省掉搜索，来源也更可靠 |
| 写明版本，如“axum 0.8” | 旧版本的文章很多，容易混在一起 |
| 要求它对照项目里的实际版本 | 最新的文档不一定适用于你的依赖 |

## 审批与非交互模式

- TUI 中每次联网前弹出审批，显示完整的搜索词或 URL。选“本次会话允许同类操作”后，本次会话的联网不再询问；`/permissions reset` 或 `/new` 撤销。
- 计划模式（`/plan`）下联网工具**可以用**：查资料是只读的，仍然逐次审批。
- 非交互模式（`run`、`chat`、`serve`）要加 `--allow-web`，否则模型看不到这两个工具：

```sh
mako run --allow-web "tokio 最新版本的 JoinSet 有什么新方法？"
```

- 子代理默认没有联网工具，需要在 `tools` 里写上，例如 `tools: [Read, Grep, WebSearch, WebFetch]`（也可以写 `web_search`、`web_fetch`）。

## 配置

都是可选项，写在 `~/.mako/config.toml`（`mako init --user` 生成）或 `--config` 指定的 TOML 里：

```toml
[web]
# enabled = false                  # 完全关闭两个联网工具
search_provider = "bocha"          # bocha | tavily | brave；不写则按环境变量自动识别
# api_key_env = "MY_SEARCH_KEY"    # 自定义 Key 所在的环境变量（需同时写 search_provider）
# endpoint = "https://..."         # 自定义搜索接口地址，例如企业网关（必须 https）
# allow_private_hosts = true       # 允许 web_fetch 访问 localhost 和内网地址（默认禁止）
```

API Key 只从环境变量读取，不写进配置文件，也不会出现在发给模型的内容里。

## 安全说明

- **内容不可信**：网页和搜索结果是外部数据，可能包含针对 AI 的恶意指令。Mako 在系统提示和工具说明里要求模型只把它们当数据；审批时也请留意模型要访问的地址。
- **内网保护**：`web_fetch` 默认拒绝 `localhost`、`127.0.0.1`、`10.x`、`192.168.x`、`169.254.169.254`（云服务器元数据）等地址，重定向的每一跳都会检查。需要读本机开发服务器的文档时，设置 `allow_private_hosts = true`。
- **代理**：遵循 `HTTPS_PROXY` / `HTTP_PROXY` / `NO_PROXY` 环境变量。
- **限制**：只读 http/https 网页和文本（HTML、Markdown、JSON、XML 等），不读 PDF 和图片；单个网页最多下载 5 MiB；30 秒超时；需要登录或由 JavaScript 渲染的页面读不到正文。

## 排错

| 现象 | 处理 |
|---|---|
| 模型说没有搜索工具 | 看 `/status` 里的联网一行。没有 Key 时不会提供 `web_search` |
| 设置了 Key 仍然没有 | 环境变量在启动时读取，请在同一个终端里设置后重新启动 |
| `API Key 无效` | 确认 Key 属于当前选中的服务，同时设置了多个时看 `search_provider` |
| `拒绝访问内网或本机地址` | 确实要读内网文档时，设置 `allow_private_hosts = true`。这会让模型能够访问你内网里的所有服务，用完请改回来 |
| 网页内容是空的或只有几行 | 页面由 JavaScript 生成，或需要登录。换成文档的 Markdown 源文件，或把内容存成文件给它 |
| 连接超时 | 检查 `HTTPS_PROXY` |

## 备选：通过 MCP 接入搜索

如果你想用其他搜索服务，或者已经在用某个搜索 MCP 服务器，可以不用内置工具，改用 [MCP](mcp.md)：

```toml
[web]
enabled = false                    # 可选：关闭内置工具，避免模型看到两套

[mcp_servers.tavily]
command = "npx"
args = ["-y", "tavily-mcp"]
env = { TAVILY_API_KEY = "${TAVILY_API_KEY}" }

[mcp_servers.brave]
command = "npx"
args = ["-y", "@brave/brave-search-mcp-server"]
env = { BRAVE_API_KEY = "${BRAVE_SEARCH_API_KEY}" }

[mcp_servers.fetch]                # 官方 fetch 服务器（Python）
command = "uvx"
args = ["mcp-server-fetch"]
```

区别：MCP 方式需要本机装 Node.js 或 uv，工具走 MCP 权限（`--allow-mcp`），计划模式下不可用；内置工具零依赖，带内网保护、分页缓存和中文编码识别。
