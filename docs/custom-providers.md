# 自定义模型供应商

> 第一次配置？[配置模型](guide/models.md)有分步说明，包括怎么填密钥。想知道地址、协议、Key 各起什么作用，见[模型、协议和密钥](concepts/models-and-protocols.md)。本文是完整参考。

Mako 内置了通义千问、千问 Token Plan、DeepSeek、智谱 GLM、Kimi、MiniMax。要接入其他服务（公司网关、OpenRouter 之类的聚合平台、各家的 Anthropic 兼容端点、本机的 Ollama/vLLM），在用户配置里加一个供应商即可，不用改代码。技术细节见[技术方案](custom-providers/04-engineering/technical-design.md)。

## 用命令添加

常用字段可以用一条命令写好，不用编辑文件：

```sh
mako providers add my-gateway --base-url https://gateway.example.com/v1 --model my-model
```

随后按提示粘贴 Key，它会存进系统凭证库。命令只改动相关的几行，文件里的注释和其他内容保持不变。

| 参数 | 说明 |
|---|---|
| `--base-url` | API 地址，新供应商必填。不含 `/chat/completions` 或 `/v1/messages` |
| `--model` | 默认模型 ID，新供应商必填 |
| `--protocol` | `openai`（默认）或 `anthropic` |
| `--models a,b` | F2 里列出的模型 |
| `--context-window` | 上下文窗口（token） |
| `--api-key-env` | 读 Key 的环境变量名，默认 `MAKO_<名字>_API_KEY` |
| `--default` | 设为默认供应商 |
| `--update` | 修改已有供应商，只改这次给出的字段；后面什么都不写就是只换 Key |
| `--key-stdin` | 从管道读取 Key，供脚本使用 |
| `--no-key` | 不询问 Key |

不提供直接写 Key 的参数，因为命令会留在 shell 历史里。其余字段（`extra_body`、`headers` 等）按下面的说明手写，之后用 `--update` 修改时会保留。实现见[技术方案](provider-add-command/04-engineering/technical-design.md)。

## 1. 生成用户配置

```sh
mako init --user        # 生成 ~/.mako/config.toml，里面全是注释掉的示例
mako providers          # 查看合并后的供应商列表
```

加载顺序：`--config 文件` > `~/.mako/config.toml` > 内置配置。设置 `MAKO_HOME` 可以把 `~/.mako` 换成别的目录。**工作区里的配置文件从不自动加载**，因为任何仓库都可能借此把你的 Key 发到它指定的服务器。

文件只需要写你要改的部分：没提到的内置供应商仍然可用，没写的设置沿用内置值。

## 2. 添加 OpenAI 兼容的供应商

请求发到 `POST {base_url}/chat/completions`。

```toml
default_provider = "my-gateway"        # 可选：设为默认

[providers.my-gateway]
base_url = "https://gateway.example.com/v1"
model = "my-model"
models = ["my-model", "my-model-mini"] # F2 里列出的模型
api_key_env = "MY_GATEWAY_API_KEY"
context_window = 128000                # 可选：模型上下文窗口
vision_models = ["my-model"]           # 可选：支持图片的模型
extra_body = { temperature = 0.2 }     # 可选：合并进请求体
```

## 3. 添加 Anthropic 兼容的供应商

加 `protocol = "anthropic"`，请求发到 `POST {base_url}/v1/messages`。`base_url` 按各家文档填，通常形如 `https://…/anthropic`（写成以 `/v1` 结尾也可以）。Key 默认放在 `x-api-key` 头。

```toml
[providers.claude-gw]
protocol = "anthropic"
base_url = "https://api.example.com/anthropic"
model = "some-model"
api_key_env = "CLAUDE_GW_KEY"
extra_body = { max_tokens = 32000, thinking = { type = "enabled", budget_tokens = 8000 } }
```

- `max_tokens` 不写时默认 32000。
- 思考用 `extra_body.thinking` 打开；思考内容会实时显示，并在多轮工具调用中按协议要求原样回传。
- 自动开启提示词缓存（状态栏显示命中率）。

## 4. 鉴权头和固定请求头

```toml
[providers.my-gateway]                 # 写在供应商小节里，其他字段同上
auth_header = "api-key"                # Key 放在哪个头；默认 OpenAI 用 Authorization: Bearer，Anthropic 用 x-api-key
headers = { "X-Title" = "Mako" }       # 不含密钥的固定头
```

`auth_header = "authorization"` 时按 `Bearer <key>` 发送，其他头直接放 Key。`headers` 里不能写 `Authorization`、`x-api-key`、`api-key` 等凭证头，Key 只能来自 `api_key_env` 或 TUI 保存到系统凭证库。

## 5. 修改内置供应商

只写要改的字段，其余沿用内置值：

```toml
[providers.qwen]
model = "qwen3.8-max"
base_url = "https://my-workspace.cn-beijing.maas.aliyuncs.com/compatible-mode/v1"
```

注意 `extra_body` 是整体替换：写了就要写全。

## 6. 本机服务

`base_url` 只允许 HTTPS，或者 `localhost`、`127.0.0.1`、`[::1]` 上的 HTTP。本机服务不校验 Key 时，把 `api_key_env` 指向一个设了任意非空值的环境变量。

```toml
[providers.local]
base_url = "http://127.0.0.1:11434/v1"
model = "qwen3:32b"
api_key_env = "LOCAL_API_KEY"
```

## 7. 字段一览

| 字段 | 必填 | 说明 |
|---|---|---|
| `protocol` | 否 | `openai`（默认）或 `anthropic` |
| `base_url` | 新供应商必填 | HTTPS，或本机 HTTP；不能带用户名密码、query、fragment |
| `model` | 新供应商必填 | 默认模型 ID |
| `api_key_env` | 新供应商必填 | 读 Key 的环境变量名；没设置时 TUI 会提示输入并存进系统凭证库 |
| `models` | 否 | F2 里额外列出的模型 ID，最多 100 个 |
| `streaming` | 否 | 默认 `true` |
| `extra_body` | 否 | 合并进请求体的参数；不能覆盖 `model`、`messages`、`tools`、`tool_choice`、`stream`、`n`（Anthropic 还有 `system`） |
| `context_window` | 否 | 上下文窗口（token），不写按 128000 |
| `vision_models` | 否 | 支持图片输入的模型，`["*"]` 表示全部 |
| `auth_header` | 否 | Key 放在哪个 HTTP 头 |
| `headers` | 否 | 固定请求头，最多 32 个，不能含凭证 |

供应商名字只能用字母、数字、`-`、`_`、`.`，最长 64 个字符。配置写错时 Mako 会报错并指出文件和字段，不会悄悄退回内置配置。

### 几个容易混淆的字段

**`context_window` 和 `max_context_tokens`**：前者描述某个模型的实际能力，写在供应商里；后者是你给所有模型设的统一上限，写在文件顶层，优先级更高。想修正错误的窗口用前者，想省钱用后者。

**`model` 和 `models`**：`model` 是默认值，`models` 只影响 F2 里列出什么。不在列表里的 ID 也可以手动输入。

**`api_key_env` 和 `auth_header`**：前者决定 Key **从哪里读**，后者决定 Key **放在请求的哪里**。

**`extra_body` 和 `headers`**：前者加进请求的 JSON 内容，后者加进 HTTP 头。厂商文档里的参数大多属于前者。

## 8. 验证一个新供应商

按顺序检查，每一步只验证一件事：

| 步骤 | 命令 | 通过说明 |
|---|---|---|
| 1 | `mako providers` | 配置文件的格式正确，已经加载 |
| 2 | `mako run --provider 名字 "回复 ok"` | 地址、协议、Key、模型 ID 都对 |
| 3 | `mako run --provider 名字 "列出当前目录的文件"` | 模型会使用工具。输出里应有 `[工具] list_files` |
| 4 | `mako run --provider 名字 --image a.png "图里是什么"` | 图片可用。需要先配置 `vision_models` |

第 3 步最容易被忽略。能聊天不代表能用工具，而没有工具，Mako 就读不了文件也改不了代码。

第 2 步失败时，可以用 `curl` 排除 Mako 的因素：

```sh
curl https://gateway.example.com/v1/chat/completions \
  -H "Authorization: Bearer $MY_GATEWAY_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{"model":"my-model","messages":[{"role":"user","content":"ok"}]}'
```

`curl` 也失败，就是地址、Key 或服务的问题；`curl` 成功而 Mako 失败，请对照 `/status` 里显示的地址。报错的含义见[常见问题](guide/troubleshooting.md#模型连接)。
