# 配置参考

## 配置文件

Mako 只读取一个配置文件，按顺序找到第一个为止：

1. `--config 文件` 指定的文件
2. `~/.mako/config.toml`，用 `mako init --user` 生成，或由 `mako providers add` 写入
3. 都没有时，使用内置配置

文件里只写要改的部分，其余沿用内置值，合并的规则见[配置是怎么合并的](../concepts/models-and-protocols.md#配置是怎么合并的)。修改后重新启动 Mako 生效。文件有错时 Mako 会报错退出，不会忽略它继续运行。

项目目录里的 `mako.toml` 不会自动加载，这样陌生仓库就无法把你的 Key 引向别的服务器。

## 顶层配置项

以下各项要写在所有 `[...]` 小节之前：

| 配置项 | 默认值 | 说明 |
|---|---|---|
| `default_provider` | `"qwen"` | 默认厂商 |
| `max_steps` | `100` | 一次任务最多调用模型的轮数，1 到 1000 |
| `timeout_secs` | `180` | 模型连续多少秒没有返回任何数据就算超时，1 到 3600 |
| `max_context_tokens` | 按模型 | 上下文预算，不小于 4096。用到 80% 时自动压缩 |
| `max_context_bytes` | 按预算 | 单次请求的字节上限，一般不用设 |
| `prompt_suggestions` | `false` | 是否开启下一句建议 |

### 什么时候需要改

| 配置项 | 建议 |
|---|---|
| `max_steps` | 大任务经常暂停时调高。更好的办法是用[目标模式](modes.md#目标模式)或把任务拆小 |
| `timeout_secs` | 模型长时间思考而不返回数据，报“超时”时调高。它计的是没有收到数据的时间，不是总时长 |
| `max_context_tokens` | 想控制费用时调低，对话会更早压缩。只想修正某个模型的窗口时，改供应商的 `context_window` |
| `max_context_bytes` | 只在服务端限制了请求体大小时才需要 |

## 配置小节

| 小节 | 用途 | 详细说明 |
|---|---|---|
| `[providers.名字]` | 模型服务 | [配置模型](models.md)、[全部字段](../custom-providers.md#7-字段一览) |
| `[mcp_servers.名字]` | MCP 服务器 | [MCP 服务器](../mcp.md) |
| `[web]` | 联网搜索 | [联网搜索](../web-search.md#配置) |
| `[[hooks.事件]]` | 自动运行的命令 | [Hooks](../hooks.md) |

## 示例

```toml
default_provider = "my-gateway"
max_steps = 200

[providers.my-gateway]
base_url = "https://gateway.example.com/v1"
model = "my-model"
api_key_env = "MY_GATEWAY_API_KEY"

[web]
search_provider = "bocha"

[mcp_servers.fs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "."]
```

## 环境变量

| 变量 | 作用 |
|---|---|
| `DASHSCOPE_API_KEY` 等 | 各厂商的 Key，见[配置模型](models.md#使用内置厂商) |
| `BOCHA_API_KEY`、`TAVILY_API_KEY`、`BRAVE_SEARCH_API_KEY` | 搜索服务的 Key，设置任意一个即可启用搜索 |
| `MAKO_HOME` | 用户配置目录，默认 `~/.mako` |
| `MAKO_PROMPT_SUGGESTIONS` | `1` 开启、`0` 关闭下一句建议，优先于配置文件 |
| `MAKO_DISABLE_KITTY_KEYBOARD` | 设为 `1` 可关闭 kitty 键盘协议，用于按键异常的终端 |
| `HTTPS_PROXY`、`HTTP_PROXY`、`NO_PROXY` | 网络代理 |

安装脚本使用的变量见[安装与升级](../installation.md)。

## 文件位置

**用户级，对所有项目生效**

| 位置 | 内容 |
|---|---|
| `~/.mako/config.toml` | 用户配置 |
| 系统凭证库 | 在界面里保存的 API Key |

**项目级，在工作区里**

| 位置 | 内容 | 提交到 Git |
|---|---|---|
| `AGENTS.md` | 项目指令 | 是 |
| `.mako/rules/`、`.mako/skills/`、`.mako/agents/` | 规则、技能、子代理 | 是 |
| `.mako/settings.json` | 项目 hooks | 是 |
| `.mako/settings.local.json` | 个人 hooks | 否 |
| `.mcp.json`、`.mako/mcp.json` | 项目 MCP 服务器 | 是，令牌用 `${变量}` 引用 |
| `.mako/ui.json` | 上次使用的模型 | 否 |
| `.mako/sessions/` | 会话记录 | 否 |
| `.mako/images/` | 发送过的图片 | 否 |

项目里的 hooks 和 MCP 服务器会在你的电脑上执行命令，所以每次会话都要先输入 `/hooks trust` 或 `/mcp trust` 才会启用。
