# 配置模型：地址、模型和密钥

接入一个模型要三样东西。它们各自的作用和背后的规则，见[模型、协议和密钥](../concepts/models-and-protocols.md)。

| 要填什么 | 在哪里填 |
|---|---|
| API 地址（endpoint） | `mako providers add` 的 `--base-url`，或配置文件 `~/.mako/config.toml` 里的 `base_url` |
| 模型 ID | `mako providers add` 的 `--model`，或配置文件里的 `model`、`models`，或在界面里按 F2 输入 |
| 密钥（API Key） | 添加时按提示粘贴、在界面里填，或设置环境变量。**不写进配置文件** |

## 先判断你属于哪种情况

| 情况 | 做法 |
|---|---|
| 用内置厂商 | 不用写配置。按 F2 选模型，按提示填 Key |
| 用内置厂商，但地址不同（如百炼工作空间专属地址） | [改内置厂商的地址](#改内置厂商的地址或默认模型) |
| 用公司网关、聚合平台或其他厂商 | [添加自己的模型服务](#添加自己的模型服务) |
| 用本机的 Ollama、vLLM 等 | [使用本机模型](#使用本机模型) |
| 电脑上装了 magpie | [使用 magpie](#使用-magpie) |

## 使用内置厂商

| 名称 | 默认模型 | Key 的环境变量 |
|---|---|---|
| `qwen`（默认） | `qwen4-max` | `DASHSCOPE_API_KEY` |
| `qwen-token-plan` | `qwen4-max` | `QIANWEN_TOKEN_PLAN_API_KEY` |
| `deepseek` | `deepseek-flash` | `DEEPSEEK_API_KEY` |
| `glm` | `glm-5.4` | `ZAI_API_KEY` |
| `kimi` | `kimi-k3.1-pro` | `MOONSHOT_API_KEY` |
| `minimax` | `MiniMax-M4` | `MINIMAX_API_KEY` |

在界面里按 F2，用 ↑↓ 选择，按 Enter 确认。这个厂商还没有 Key 时，会接着让你填。

列表里没有你要的模型时，先选中对应厂商的任意一行，按 Ctrl+U 清空下面的“模型 ID”，输入新的 ID，再按 Enter。

`qwen` 和 `qwen-token-plan` 是两套服务，Key 不通用。Token Plan 的 Key 以 `sk-sp-` 开头。

## 添加自己的模型服务

### 用一条命令添加（推荐）

```sh
mako providers add my-gateway --base-url https://gateway.example.com/v1 --model my-model
```

出现 `API Key:` 时粘贴 Key 并按 Enter。Key 不会显示出来，只显示字符数，保存在系统凭证库里。直接按 Enter 可以跳过，按 Esc 则取消，不做任何改动。

然后启动，发一句“你好”确认能用：

```sh
mako tui --provider my-gateway
```

常见的变化：

```sh
# Anthropic 兼容的服务
mako providers add claude-gw --protocol anthropic --base-url https://api.example.com/anthropic --model some-model

# 设为默认，并写明 F2 里的模型和上下文窗口
mako providers add corp --base-url https://llm.corp.example.com/v1 --model corp-large --models corp-large,corp-small --context-window 200000 --default

# 以后换模型：只改给出的字段，Key 不用重填
mako providers add my-gateway --update --model new-model

# 只换 Key
mako providers add my-gateway --update
```

脚本里用 `--key-stdin` 从管道传入 Key，例如在 PowerShell 里：

```powershell
Get-Content key.txt | mako providers add my-gateway --base-url https://gateway.example.com/v1 --model my-model --key-stdin
```

不要把 Key 直接写在命令里，它会留在 shell 历史中。

需要自定义请求头、附加请求参数时，按下面的步骤编辑配置文件。两种方式写的是同一个文件，可以混用。

### 手写配置文件

下面分四步。

#### 第 1 步：生成配置文件

```sh
mako init --user
```

这会创建 `~/.mako/config.toml`，里面是注释掉的示例。文件已经存在时命令会报错，不会覆盖，直接编辑原文件即可。

#### 第 2 步：填地址和模型

先看服务的文档，确认它兼容哪种接口。

**OpenAI 兼容**（多数网关和厂商）：

```toml
default_provider = "my-gateway"

[providers.my-gateway]
base_url = "https://gateway.example.com/v1"
model = "my-model"
models = ["my-model", "my-model-mini"]
api_key_env = "MY_GATEWAY_API_KEY"
```

**Anthropic 兼容**，多写一行 `protocol`：

```toml
default_provider = "claude-gw"

[providers.claude-gw]
protocol = "anthropic"
base_url = "https://api.example.com/anthropic"
model = "some-model"
api_key_env = "CLAUDE_GW_KEY"
```

各行的意思：

- `my-gateway` 是你起的名字，会出现在 F2 列表里。
- `base_url` 填到接口路径之前为止。Mako 会自动补上后半段：OpenAI 兼容补 `/chat/completions`，Anthropic 兼容补 `/v1/messages`。**不要把后半段也写进去**，否则会请求到错误的地址。
- `model` 是默认模型，ID 要和服务商文档里的完全一致。
- `models` 是 F2 里列出的可选模型，可以不写。
- `api_key_env` 填的是**环境变量的名字**，不是 Key 本身。
- `default_provider` 让 Mako 默认使用它，可以不写。

`default_provider` 必须放在所有 `[...]` 小节之前，否则会被当成小节里的字段。

#### 第 3 步：检查配置

```sh
mako providers
```

列表里应当出现你的服务，行尾标着“自定义”。配置写错时，这条命令会指出是哪个文件、哪个字段。

#### 第 4 步：填 Key 并试一下

重新启动 `mako`（配置只在启动时读取）。没有 Key 时会自动出现填写页面。如果进入后不是新加的服务，按 F2 选中它。

发一句“你好”，收到回复就说明地址、模型和 Key 都对了。Key 页面只检查格式，填错的 Key 要到这一步才会报错。

Key 保存之后，也可以在命令行里试：

```sh
mako run --provider my-gateway "你好"
```

## 填写和更换密钥

有两种方式，选一种即可。

**在界面里填（推荐）。** 按 F3 或输入 `/key`，粘贴后按 Enter，保存到系统凭证库。按 Ctrl+R 则只在这次运行中使用，不保存。F3 改的是当前厂商的 Key，要改别家的，先用 F2 切过去。

**用环境变量。** 适合脚本和 CI。变量名就是 `api_key_env` 里写的那个：

```sh
export MY_GATEWAY_API_KEY='你的 Key'
```

要长期生效，把这行加进 `~/.zshrc`，再重新打开终端。注意这样 Key 会以明文留在该文件里。

几条规则：

- 两边都有时，**环境变量优先**。所以在界面里换了 Key，下次启动却还在用旧的，多半是环境变量没改。
- 保存的 Key 按“厂商名 + API 地址”区分。改了名字或 `base_url`，需要重新填一次。
- 在界面里保存过的 Key，`mako run` 等命令也能用。
- 输入 `/status`，可以看到当前的模型、API 地址和 Key 的来源，不会显示 Key 本身。

## 改内置厂商的地址或默认模型

用同样的名字建一节，只写要改的字段：

```toml
[providers.qwen]
base_url = "https://my-workspace.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
model = "qwen3.8-max"
```

## 使用本机模型

```toml
[providers.local]
base_url = "http://127.0.0.1:11434/v1"
model = "qwen3:32b"
api_key_env = "LOCAL_API_KEY"
```

本机服务通常不校验 Key，但 Mako 仍要求有一个值，随便填几个字母即可。

只有 `localhost`、`127.0.0.1` 和 `[::1]` 可以用 `http://`。局域网里的其他机器也必须用 HTTPS。

## 完整例子：公司网关加个人备用

平时用公司网关，偶尔切到自己的 DeepSeek，另外配一个本机模型处理敏感代码：

```toml
default_provider = "corp"

[providers.corp]
base_url = "https://llm.corp.example.com/v1"
model = "corp-large"
models = ["corp-large", "corp-small"]
api_key_env = "CORP_LLM_KEY"
auth_header = "api-key"            # 这个网关不用 Authorization
context_window = 200000            # 网关文档写明的窗口

[providers.deepseek]
model = "deepseek-v4-pro"          # 内置厂商，只改默认模型

[providers.local]
base_url = "http://127.0.0.1:11434/v1"
model = "qwen3:32b"
api_key_env = "LOCAL_API_KEY"
context_window = 32000
```

建议给自定义服务写上 `context_window`。Mako 不知道网关后面是什么模型，不写就按 128,000 处理：实际更大时会过早压缩对话，实际更小时会在对话变长后报错。本机模型尤其要留意，它们的实际窗口往往由启动参数决定。

## 使用 magpie

[magpie](https://github.com/yetone/magpie) 是一个本机模型网关。它在运行时，不用写配置，也不用填 Key：

```sh
mako tui --provider magpie
```

模型列表直接从 magpie 读取，F2 可以切换。

## 只临时换一次

命令行参数只影响这次运行：

```sh
mako tui --provider deepseek
mako run --provider glm --model glm-5.3 "解释 src/main.rs"
mako run --base-url https://other.example.com/v1 "你好"
```

`--base-url` 只替换地址，协议和 Key 变量名仍来自所选厂商。Key 会发往这个地址，请确认它可信。

## Mako 最终用哪个模型

界面启动时按这个顺序决定：

1. 命令行的 `--provider`、`--model`
2. 这个项目上次使用的模型，记在 `.mako/ui.json`
3. 配置文件的 `default_provider`
4. 内置默认：`qwen` 的 `qwen4-max`

所以改了 `default_provider` 之后，**以前打开过的项目仍会用上次的模型**，按 F2 切换一次即可。`mako run` 等命令不看第 2 条。

## 怎么选模型

| 任务 | 建议 |
|---|---|
| 跨多个文件的修改、排查疑难问题 | 能力最强的模型。它走的弯路少，总费用不一定更高 |
| 解释代码、写注释、小改动 | 便宜快速的模型 |
| 看截图、设计稿 | 支持图片的模型 |
| 很长的任务 | 上下文窗口大的模型，压缩次数少 |

编码任务要求模型会使用工具。有些小模型只会聊天，表现为只说“我将修改文件”，却没有真正动手。遇到这种情况请换模型，改配置解决不了。

## 更多选项

上下文窗口、图片支持、自定义请求头、附加请求参数等，见[自定义模型供应商](../custom-providers.md)。报错时见[常见问题](troubleshooting.md#模型连接)。
