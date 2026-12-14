# 给编码 Agent 加联网：难的不是发 HTTP 请求

> 对应功能：[PR #38](https://github.com/BiuBiuHu/mako/pull/38)（2026-12-14）
> 技术方案：[web-search](../web-search/04-engineering/technical-design.md)，使用手册：[web-search.md](../web-search.md)
> 关键词：`web_search`、`web_fetch`、装饰器、权限、SSRF、DNS 重绑定、HTML → Markdown、分页缓存

## 1. 为什么要联网

模型的训练数据有截止时间。编码 Agent 最常卡住的几类问题偏偏都依赖“新”信息：

- 依赖升级了大版本，API 改名了；
- 一条从没见过的报错；
- 用户贴了一个文档链接，说“按这个来”。

在这之前，Mako 的模型只能用 `run_command` 拼 `curl`：需要 Shell 权限（权限过大），拿到的是原始 HTML（几万字节的 `<script>` 浪费上下文），也没有搜索能力。

实现“发一个 HTTP 请求”只要几行代码。真正的难点是这四个：

1. **安全**：模型可能被网页里的提示注入诱导去访问 `http://169.254.169.254/`（云服务器元数据）或内网后台，再把结果带出去。
2. **上下文成本**：网页 HTML 里正文往往不到 10%。
3. **国内可用性**：国外搜索 API 不一定稳定，中文站还有 GBK 编码。
4. **多家搜索 API 格式各不相同**。

## 2. 两个工具

- **`web_fetch`**：下载 http(s) 网页，去掉导航、脚本、表单等页面框架，用 `htmd` 转成 Markdown，按字符分页返回；同一 URL 15 分钟内翻页不重复下载。
- **`web_search`**：调用用户配置的搜索 API（博查、Tavily、Brave），统一成 `title / url / snippet / published`。没配 Key 时这个工具不出现。

## 3. 接入方式：装饰器 `WebTools<T>`

```
WebTools<McpTools>
  ├─ web_fetch / web_search → 自己处理
  └─ 其它工具 → McpTools ─┬─ WorkspaceTools（文件、Shell、grep/glob）
                          └─ McpHub（mcp__* 工具）
```

`WebTools` 实现 `ToolExecutor` 的全部方法：联网工具自己处理，其余全部转发给内层。在 `apps/mako/src/main.rs` 的 `build_agent()` 里一行接入：

```rust
WebTools::new(McpTools::new(workspace, hub), config.web.clone())
```

为什么不塞进现有结构：

| 方案 | 问题 |
|---|---|
| 塞进 `WorkspaceTools` | 语义是“工作区内的操作”；而且多处用 `Self { root, permissions }` 临时克隆，加一个带 HTTP 客户端和缓存的字段要改很多地方 |
| 塞进 `McpTools` | 名不副实；不用 MCP 的宿主就拿不到联网 |
| **装饰器（选用）** | 零侵入，任何执行器都能套；测试里可以直接 `WebTools<WorkspaceTools>` |

装饰器的代价要记住：trait 以后加了带默认实现的方法，**编译器不会提醒你转发**，内层的实现会被默认实现悄悄遮住。

> 经验一：给一个已有系统加能力时，优先找“包一层”的位置，而不是往已有结构里塞字段。但要记得装饰器的转发义务。

## 4. 权限：新增 `web`，复用已有审批

联网会把搜索词和 URL 发给第三方，可能带出代码片段或内部域名；被提示注入时还可能成为数据外带通道。这是“对外可见”的操作，应该让用户看见。

| 方案 | 问题 |
|---|---|
| 复用 `shell` 权限 | 授予联网 = 授予任意命令执行 |
| 免审批（像 `read_file`） | 对外发送内容却不让用户知道 |
| **独立的 `PermissionKind::Web`（选用）** | 交互模式逐次审批（可“本次会话允许”），非交互模式需要 `--allow-web` |

`required_permission()` 对联网工具返回 `Some(PermissionKind::Web)`，Agent 就会走已有的 `Approvals::request()`。**没有写一行新的审批代码**。`Permissions.web` 带 `#[serde(default)]`，旧会话和旧协议 JSON 仍能解析。

### 计划模式的例外

计划模式禁止所有需要权限的工具，唯独放行 `web`：

```rust
required_permission(name).is_some_and(|p| p != Web)
```

计划模式的原则是“不产生副作用”，联网读取对工作区没有副作用，而且做方案时查文档最有价值。仍然逐次审批，不会悄悄联网。MCP 不放行，因为 MCP 工具可能有副作用（建 issue、写数据库），Mako 无法区分。

## 5. SSRF：只检查主机名是不够的

`crates/mako-sdk/src/web/fetch.rs` 的流程：

1. `parse_url()`：只收 http/https，拒绝带用户名密码的 URL。
2. `check_host()`：IP 字面量直接检查；域名用 DNS 解析，**任何一个**地址落在内网范围就拒绝（攻击者可以让一个域名同时解析到公网和内网）。
3. `client_for()`：关闭自动重定向；用 `resolve_to_addrs(host, 已检查的地址)` 把 IP **钉住**，reqwest 不会再做第二次 DNS 查询。
4. `fetch()`：最多 5 次重定向，**每一跳**都重新执行 2、3 步。
5. `read_capped()`：流式读，超过 5 MiB 停止并标记截断。

三种绕过和对应的防线：

| 绕过方式 | 防线 |
|---|---|
| 域名解析到 `127.0.0.1` | 检查解析结果，而不是字符串 |
| DNS 重绑定：第一次返回公网，第二次返回内网 | 钉住检查过的 IP |
| 公网页面 302 到内网 | 关闭自动重定向，逐跳检查 |

内网范围覆盖本机、私有网段、`169.254`（云元数据）、CGNAT、IPv6 ULA，以及 IPv4 映射的 IPv6 地址。

一个务实的例外：本地 DNS 解析失败但设置了代理时，不做本地检查，交给代理（企业内网常见本地 DNS 不解析外网域名，否则完全不可用）。这一点写进了已知限制。`allow_private_hosts = true` 可以关掉整个检查。

> 经验二：安全检查要放在“真正发生连接的那个地址”上，而不是用户给的字符串上。检查和使用之间的任何间隙（第二次 DNS、重定向）都是漏洞。

## 6. 上下文成本：清洗 + 分页

### 6.1 HTML → Markdown

选了 `htmd` 0.7（turndown.js 的 Rust 移植）：

| 方案 | 结论 |
|---|---|
| `html2text` | 输出纯文本，丢掉标题层级、代码块、链接 |
| `html2md` | 维护不活跃 |
| 自己写 | 表格、嵌套列表、`<pre>` 边界情况太多 |
| **`htmd`（选用）** | 通过 turndown 全部测试；支持自定义元素处理器；`rust-version = 1.85` 与 Mako 的 MSRV 一致 |

三类定制：

- `head script style noscript svg iframe form nav footer aside …` 整段丢弃；
- `img` 只保留 alt 文字（模型看不到图片，图片链接纯属浪费）；
- `a` 的相对链接用**最终 URL**补全成绝对地址，模型可以直接把链接再交给 `web_fetch`。

没有做 Readability 式的正文提取：对文档站误判率不低，简单的标签黑名单已经去掉大部分噪声，剩下的交给分页。

### 6.2 分页而不是让模型总结

默认返回 20,000 字符，带 `truncated` 和 `next_start_char`，模型自己决定要不要往下读。按**字符**而不是字节切，避免切断中文。缓存放内存，最多 16 页、15 分钟过期，不落盘。

为什么不像有的 Agent 那样用小模型先总结网页：Mako 只有一个模型配置，再调一次等于费用翻倍。

### 6.3 中文编码

国内不少老文档站仍是 GBK/GB2312。reqwest 的 `charset` 特性只看响应头，很多站只在 `<meta>` 里声明，所以自己做了“响应头 → 前 4 KB 的 meta → UTF-8”三级判断，用的是 reqwest 本来就依赖的 `encoding_rs`。

## 7. 三家搜索 API：把差异压进两个纯函数

| | 博查 | Tavily | Brave |
|---|---|---|---|
| 请求 | `POST` + `Bearer` | `POST` + `Bearer` | `GET` + `X-Subscription-Token` |
| 结果位置 | `data.webPages.value[]` | `results[]` | `web.results[]`（带 `<strong>` 高亮） |
| 错误 | HTTP 200 + `code != 200` | HTTP 状态码 | HTTP 状态码 |

`search.rs` 里 `build()` 返回一个 `Request` 枚举（**数据**，不是已发出的请求），`parse()` 把三种响应统一成同一结构。网络部分只有一个 `search()`。这样请求体和解析都能直接单测，不需要网络。

Key 管理：只从环境变量读（`BOCHA_API_KEY` / `TAVILY_API_KEY` / `BRAVE_SEARCH_API_KEY`），只放在 HTTP 头里，`SearchBackend` 手写 `Debug` 不打印 Key；自定义 `endpoint` 必须 https（本机地址除外），否则 Key 会明文传输。

> 经验三：把“每家不一样”的部分写成“数据进、数据出”的纯函数，IO 只留一个出口。

## 8. 验证

- 单测覆盖 URL 和内网判定、HTML 清洗、GBK 解码、三家 API 的请求和响应。
- `crates/mako-sdk/tests/web.rs` 用本地 HTTP 服务测重定向、分页缓存（翻页只发 2 个请求）、默认配置下请求根本到不了本机服务、Key 只出现在请求头。
- `crates/mako-runtime/tests/web.rs`：审批类型是 `Web`、审批前不发请求、会话授权后不再询问、拒绝后不发请求、计划模式下可用。
- PTY 验收 `scripts/acceptance_web.py`：一个本地服务同时扮演模型、博查 API 和 GBK 文档页，走完整个审批流程；`--real-url https://pypi.org/project/requests/` 用真实网页验证了 DNS、TLS 和 HTTPS 代理路径，转换后 55,560 字符。
- 真实搜索 API 没有测过（需要付费 Key）。

## 9. 留下的限制

- JavaScript 渲染的页面只能拿到空壳；需要登录的页面读不到。
- 只处理文本类内容，PDF、图片直接报错。
- 走代理且本地 DNS 不可用时，内网检查交给代理。
- `htmd` 对 `<pre>` 内不含 `<code>` 的代码块输出为普通文本。

## 10. 可以带走的经验

1. “能联网”是五行代码，“安全地、省上下文地联网”才是工作量所在。
2. 新能力用装饰器接入，复用已有的权限和审批。
3. SSRF 防护的关键是“检查的地址 = 连接的地址”，并且每一跳都检查。
4. 给模型的内容先清洗再分页，让模型自己决定读多少。
5. 多厂商适配写成纯函数，测试不依赖网络。
