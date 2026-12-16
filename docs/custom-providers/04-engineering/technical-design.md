# 自定义模型供应商：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-16 | 初版：用户级配置 `~/.mako/config.toml`、按厂商逐字段合并、`protocol`（OpenAI / Anthropic）、`auth_header`、`headers`；抽出共用 HTTP 传输层；新增 Anthropic Messages 协议实现 |

使用手册见 [custom-providers.md](../../custom-providers.md)。

## 1. 一句话结论

用户在 `~/.mako/config.toml` 里写一个 `[providers.<名字>]` 表，填 `base_url`、`protocol`、`api_key_env`、`model`，就多了一个和内置厂商地位相同的供应商：启动时自动加载、F2 里能选、Key 照样存系统凭证库。实现分三层：**配置层**把用户文件按厂商逐字段合并到内置配置上；**传输层** `provider/http.rs` 统一处理鉴权头、自定义头、重试、限长和 SSE 分帧；**协议层**按 `protocol` 选 `OpenAiCompatible`（Chat Completions）或新加的 `AnthropicMessages`（Messages API），两者对上都是同一个 `ModelProvider` trait，Agent 主循环一行没改。

## 2. 要解决的问题

改动前，Mako 其实已经“配置驱动”：六家内置厂商都只是 `Config::default()` 里的一行 `ProviderConfig`。但用户想接自己的服务时有四个障碍：

1. **没有自动加载的配置文件**。唯一入口是 `--config 路径`，每次启动都要带；TUI 里双击启动根本没法带参数。
2. **写了配置，内置厂商就没了**。`providers` 是 `BTreeMap`，serde 反序列化时整张表替换默认值。用户只想加一个网关，结果 qwen、deepseek 全消失，必须把 `mako init` 生成的整份内置配置抄一遍；以后内置目录更新了，他的文件也跟不上。
3. **只会说 OpenAI Chat Completions**。很多服务（Claude 官方、各家为 Claude Code 准备的 `/anthropic` 兼容端点、企业 LLM 网关）只提供 Anthropic Messages 协议，或者在那条路上功能更全（显式缓存、带签名的思考块）。
4. **鉴权头写死成 `Authorization: Bearer`**。Azure 风格网关要 `api-key: <key>`，Anthropic 要 `x-api-key: <key>`；有的网关还要求带固定的 `X-Title`、`anthropic-beta` 之类的头。

同时有几条不能破坏的约束：

- Key 不能写进配置文件（配置文件常被提交、分享），也不能被配置的 `headers` 绕过这条规则。
- **工作区不是可信来源**：项目里的文件可以由任何人提交，绝不能自动加载里面的供应商配置（否则一个仓库就能把你的 Key 发到它指定的服务器）。
- 流式完整性规则（不完整的回复绝不执行工具，见 [model-provider](../../model-provider/04-engineering/technical-design.md) §4.4）在新协议上必须同样成立。
- 老用户的 `--config` 文件、会话文件、凭证库条目全部继续可用。

## 3. 架构与数据流

### 3.1 组件关系

```mermaid
flowchart TB
  subgraph 配置层["配置层 crates/mako-sdk/src/config.rs"]
    FILE["--config 文件 或 ~/.mako/config.toml"] -->|"Config::resolve"| MERGE["Config::from_toml<br/>按厂商逐字段合并"]
    DEFAULT["Config::default()<br/>六家内置厂商"] --> MERGE
    MERGE --> CFG["Config.providers: BTreeMap&lt;名字, ProviderConfig&gt;"]
  end
  subgraph 宿主["宿主 apps/mako"]
    CFG --> SEL["select_provider / F2 选择器"]
    SEL --> KEY["secrets::resolve_key<br/>环境变量 → 系统凭证库(名字|base_url)"]
    KEY --> BUILD["provider::build(config, key, timeout)"]
  end
  subgraph 协议层["协议层 crates/mako-sdk/src/provider/"]
    BUILD -->|"protocol = openai"| OAI["OpenAiCompatible<br/>provider.rs + streaming.rs"]
    BUILD -->|"protocol = anthropic"| ANT["AnthropicMessages<br/>anthropic.rs"]
    OAI --> HTTP["http::Http<br/>鉴权头 · headers · 重试 · 限长 · SSE 分帧 · 脱敏"]
    ANT --> HTTP
  end
  OAI --> TRAIT["Box&lt;dyn ModelProvider&gt;"]
  ANT --> TRAIT
  TRAIT --> AGENT["mako-runtime Agent（未改动）"]
```

依赖方向没变：`mako-sdk` 不知道 TUI 和凭证库，宿主只通过 `provider::build` 拿到一个 trait 对象。

### 3.2 启动时序

```mermaid
sequenceDiagram
  participant U as 用户
  participant M as main.rs execute
  participant C as Config
  participant S as secrets
  participant P as provider::build
  U->>M: mako（不带 --config）
  M->>C: Config::resolve(None)
  C->>C: user_config_path() = $MAKO_HOME 或 ~/.mako + /config.toml
  alt 文件存在
    C->>C: load → from_toml（合并 + validate）
  else 不存在
    C->>C: Config::default()
  end
  C-->>M: (Config, 读到的文件路径)
  M->>S: resolve_key(名字, base_url, env[api_key_env])
  S-->>M: Key
  M->>P: build(ProviderConfig, Key, timeout_secs)
  P-->>M: Box<dyn ModelProvider>
  M->>M: Agent::new(provider, …)
```

文件存在但内容有错时，`resolve` **直接报错并带上文件路径**，不静默退回内置配置：用户以为自己的网关生效了、实际在用 qwen 计费，这比启动失败糟糕得多。

## 4. 关键代码路径

### 4.1 配置结构：`ProviderConfig` 的三个新字段

位置：`crates/mako-sdk/src/config.rs`

```rust
pub enum Protocol { #[default] Openai, Anthropic }   // TOML 里写 "openai" / "anthropic"

pub struct ProviderConfig {
    pub protocol: Protocol,                 // 新增，默认 openai
    pub base_url: String,
    pub model: String,
    pub models: Vec<String>,
    pub streaming: bool,
    pub api_key_env: String,
    pub extra_body: Map<String, Value>,
    pub vision_models: Option<Vec<String>>,
    pub context_window: Option<usize>,
    pub auth_header: Option<String>,        // 新增：Key 放哪个头
    pub headers: BTreeMap<String, String>,  // 新增：固定的非密钥请求头
}
```

三个新字段都带 `#[serde(default, skip_serializing_if = ...)]`：

- 旧配置文件不写它们，反序列化得到默认值，行为完全不变；
- 序列化内置配置（`mako init` 旧版、测试里的往返）时不会多出这三个键。测试 `serialized_builtins_do_not_mention_new_defaults` 锁住了这一点。

两个派生方法把“协议决定的默认值”集中在一处，别处不用 `match protocol`：

| 方法 | 作用 |
|---|---|
| `auth_header_name()` | 显式 `auth_header` 优先；否则 OpenAI → `authorization`，Anthropic → `x-api-key` |
| `endpoint()` | OpenAI：`{base_url}/chat/completions`；Anthropic：`{base_url}/v1/messages`，若 `base_url` 已以 `/v1` 结尾则只拼 `/messages` |

**为什么 Anthropic 的 `base_url` 不带 `/v1`？** 跟官方 SDK 和 Claude Code 的 `ANTHROPIC_BASE_URL` 习惯一致：DeepSeek、Kimi、智谱给出的兼容地址都是 `https://…/anthropic` 这种形式，用户直接复制即可。同时兼容写了 `/v1` 的人，避免拼出 `/v1/v1/messages`。

### 4.2 加载与合并：`Config::resolve` / `Config::from_toml`

`resolve(explicit)` 决定读哪个文件：`--config` > `user_config_path()` > 内置。`user_config_dir()` 先看 `MAKO_HOME`，再看 `HOME`（Windows 是 `USERPROFILE`）下的 `.mako`。没有用 `dirs` 之类的 crate：规则只有两行，自己写更透明，也不会在 macOS 上被放到 `~/Library/Application Support` 这种用户找不到的地方。

`from_toml(text)` 是合并的核心，按步骤：

1. `toml::from_str` 解析成通用的 `toml::Table`；
2. **先把 `providers` 表拿出来**，剩下的顶层键反序列化成 `Config`。因为 `Config` 有 `#[serde(default)]`，没写的顶层字段（`max_steps`、`timeout_secs` …）取默认值，`providers` 此时是完整的六家内置；
3. 遍历用户的每个 `[providers.<名字>]`：
   - 名字是内置的：把内置 `ProviderConfig` **序列化回 `toml::Table`**，用用户表的键覆盖（`Table::extend`），再反序列化；
   - 名字是新的：从空表开始，等于要求用户写全 `base_url`、`model`、`api_key_env`；
   - 反序列化错误包一层 `providers.<名字> 配置无效`，`deny_unknown_fields` 让 `modle = ...` 这种拼写错误直接报出来；
4. 最后 `validate()` 整体校验。

```text
内置 qwen:  {base_url=dashscope, model=qwen4-max, api_key_env=DASHSCOPE_API_KEY, extra_body={enable_thinking…}}
用户写:      [providers.qwen] model = "qwen3.8-max"
合并结果:    {base_url=dashscope, model=qwen3.8-max, api_key_env=DASHSCOPE_API_KEY, extra_body={enable_thinking…}}
```

**为什么“序列化回表再覆盖”，而不是给每个字段写 `Option` 再手动合并？** 后者要维护一份和 `ProviderConfig` 平行的 `ProviderOverride` 结构，每加一个字段都要改两处，漏改就是 bug。借 serde 往返，合并逻辑对字段无感知，新字段自动支持。代价是只能做**浅合并**：用户写了 `extra_body` 就整张替换内置的 `extra_body`。这是刻意的：`extra_body` 里的参数互相关联（例如 `thinking_budget` 依赖 `enable_thinking`），深合并会拼出用户没写、也看不到的组合。

### 4.3 校验：`ProviderConfig::validate` 与名字规则

新增的规则和理由：

| 规则 | 理由 |
|---|---|
| 厂商名只能是 1..64 个 `[A-Za-z0-9_.-]` | 名字会出现在界面、工作区偏好 `.mako/ui.json` 和凭证库账户名 `名字|地址` 里 |
| 最多 64 个厂商 | 防止配置膨胀拖慢 F2 列表；远超实际需要 |
| `headers` 不能设 `authorization`、`x-api-key`、`api-key`，也不能设当前的 `auth_header` | **Key 只能来自 `api_key_env` 或系统凭证库**。否则用户会把 Key 明文写进 `headers`，绕过“配置文件不存 Key”这条底线 |
| `headers`/`auth_header` 不能设 `host`、`content-length`、`content-type`、`transfer-encoding`、`connection`、`accept-encoding` | 这些由 reqwest 管理，手动设置会造成请求损坏或请求走私类问题 |
| 头名必须是 RFC 7230 token，值必须是可打印 ASCII、≤1024 字节 | 拒绝换行（头注入）和不可见字符，错误在启动时报而不是请求时 |
| Anthropic 的 `extra_body` 不能覆盖 `system` | 和原有的“不能覆盖 `model/messages/tools/…`”同理：这些字段由协议层生成 |
| `base_url` 仍然只允许 HTTPS 或本机 HTTP | 沿用原规则；本机 HTTP 让 Ollama、vLLM、LM Studio、测试假服务器可用 |

### 4.4 传输层：`provider/http.rs` 的 `Http`

原来 `OpenAiCompatible` 自己持有 `reqwest::Client` 和 Key，重试循环、限长读取、SSE 分帧在 `complete` 和 `complete_stream` 里各写了一遍。加第二个协议前先把它们抽出来，两个协议共用：

| 方法 | 作用 |
|---|---|
| `Http::new(config, key, timeout, extra)` | 建 client（`read_timeout` 空闲超时、15s 连接超时、TCP keepalive、**不跟随重定向**），并预先组装 `HeaderMap`：协议头（如 `anthropic-version`）→ 用户 `headers`（可覆盖协议头）→ 鉴权头（最后插入，谁也覆盖不了）。鉴权头值调用 `set_sensitive(true)`，不会出现在 reqwest 的 Debug 输出里 |
| `post(endpoint, body)` | 发送；429/5xx 最多重试到第 3 次（`Retry-After` 优先，否则 1s、2s，上限 30s）；返回 `Sent { response, status, sse }`，此时 body 一个字节都没读 |
| `read_body` | 读完整 body，16 MiB 上限（不依赖 `Content-Length`） |
| `read_sse(response, on_event)` | 按字节找 `\n` 切行、累积 `data:` 行、空行交给 `on_event`；`on_event` 返回 `true` 表示回复完整，立即停止读取；256 MiB 防失控上限 |
| `status_error` / `send_error` / `body_error` / `redact` | 统一的错误文本与 Key 脱敏；连接级失败仍是有类型的 `StreamInterrupted`，Agent 主循环据此重试 |

**为什么 `read_sse` 忽略 `event:` 行？** Anthropic 的每个事件都带 `event: xxx` 行，但 `data` 里的 JSON 同样有 `"type": "xxx"`；OpenAI 根本没有 `event:` 行。只看 `data`，两种协议就能共用一个分帧器。

**为什么最后一个没有空行结尾的事件被丢弃？** 没有空行说明连接在事件中途断开，内容可能是半截 JSON。交给协议层的完整性检查去报 `StreamInterrupted`（可重试），比把半截 JSON 解析失败报成“无效的流式 JSON”（不可重试）更准确。

`OpenAiCompatible` 的流式路径重构后只剩协议相关的部分：

```rust
let mut sent = self.http.post(&self.config.endpoint(), &body).await?;
if !sent.sse { /* 服务端忽略 stream:true → 读整包走 parse_completion */ }
let mut acc = Accumulator::default();
self.http.read_sse(&mut sent.response, |data| { acc.event(data, emit)?; Ok(acc.done) }).await?;
acc.complete()
```

原有 `apps/mako/tests/protocol.rs` 全部测试未改断言、全部通过，证明重构没有改变 OpenAI 路径的行为（重试、脱敏、断流类型、非 SSE 回退）。

### 4.5 协议选择：`provider::build`

```rust
pub fn build(config, api_key, timeout_secs) -> Result<Box<dyn ModelProvider>> {
    Ok(match config.protocol {
        Protocol::Openai    => Box::new(OpenAiCompatible::new(config, api_key, timeout_secs)?),
        Protocol::Anthropic => Box::new(AnthropicMessages::new(config, api_key, timeout_secs)?),
    })
}
```

宿主里原来直接 `OpenAiCompatible::new` 的两处（`apps/mako/src/main.rs` 的 `build_agent`、`apps/mako/src/ui.rs` 的 F2 切换）改为调用它。两个构造函数都会检查 `protocol` 和自己匹配，防止有人绕过 `build` 用错实现。

### 4.6 Anthropic Messages：请求转换

位置：`crates/mako-sdk/src/provider/anthropic.rs`

Agent 的历史始终是 OpenAI 形状的 `Vec<Message>`（`role` + `content` + `tool_calls` + `tool_call_id` + `extra`）。**选择在协议层做双向翻译，而不是把内部消息模型改成中立格式**：会话文件、压缩、`/undo`、团队模式、JSONL 协议都依赖现在的 `Message`，改模型要动几十处；翻译集中在一个文件里，可以单独测试。

`request_body_with(messages, tools, options)` 的步骤：

1. 基础字段：`model`、`max_tokens = 32000`（Messages API 必填；`extra_body.max_tokens` 可覆盖）、`stream`；
2. 有工具时 `convert_tools`：`{type:"function", function:{name, description, parameters}}` → `{name, description, input_schema}`，`tool_choice = {type:"auto"}`；
3. 合并 `extra_body`，再按 `RequestOptions` 关思考 / 设输出上限（复用 `ProviderConfig::disable_thinking` / `set_max_output_tokens`，两者都加了 Anthropic 分支：思考用 `{"type":"disabled"}`，上限只认 `max_tokens`）；
4. 根据**最终 body** 判断本次是否开着思考（`thinking.type` 是 `enabled`/`adaptive`）；
5. `wire_messages` 先处理图片（视觉判断、最近 N 张、文件丢失的占位文字，和 OpenAI 路径完全同一套逻辑），再 `convert_messages` 翻译：

| 内部消息 | Messages 请求 |
|---|---|
| `system` | 收集到顶层 `system: [{type:"text", text}]` |
| `user`（含图片 parts） | `{role:"user", content:[text…, {type:"image", source:{type:"base64", media_type, data}}]}`，图片从 data URL 拆出 |
| `assistant` | `content:[思考块…, {type:"text"}, {type:"tool_use", id, name, input}]`；`input` 是解析后的 JSON 对象，解析失败用 `{}`（Agent 已经为它回了错误结果，这里只保证这一轮请求本身合法） |
| `tool` | `{role:"user", content:[{type:"tool_result", tool_use_id, content}]}` |

然后**合并相邻同角色消息**：一批多个工具结果加上随后用户插话，会变成一个 user 轮次里的多个块，满足 Messages API “user/assistant 交替”的要求。空文本块直接丢弃（API 拒绝空 text 块），因此空消息也会被跳过。

6. **显式缓存标记**：在 `system` 最后一块和最后一条消息的最后一块加 `cache_control: {type:"ephemeral"}`。Messages API 的缓存前缀顺序是 tools → system → messages，所以 system 上的断点顺带覆盖了工具定义；最后一条消息上的断点让下一轮复用到这一轮为止的全部内容。思考块不能加 `cache_control`，所以跳过。

**为什么默认开缓存标记、不给开关？** 为 Claude Code 准备的兼容网关都会收到 Claude Code 自带的 `cache_control`，它们必须接受；而不开的代价是每轮重新计费整个上下文。状态栏的缓存命中率（`PromptCache::from_usage` 早就认识 `cache_read_input_tokens`）可以直接看到效果，PTY 验收里是 88%。

### 4.7 Anthropic Messages：流式解析与完整性

`Accumulator` 按 `index` 收集内容块：

```rust
enum Block {
    Text(String),
    Thinking(Map<String, Value>),   // thinking / redacted_thinking，原样保留以便回放
    ToolUse { id, name, json: String, initial: Value },
    Other,                          // 服务端工具、引用等本客户端不用的块
}
```

| 事件 | 处理 |
|---|---|
| `message_start` | 校验 `role = assistant`，记录初始 `usage`（含 `input_tokens`、缓存读写） |
| `content_block_start` | 建块；`text` 初始文本立即 `emit(Text)`；`thinking` 初始文本 `emit(Reasoning)`；工具最多 32 个、块最多 256 个 |
| `content_block_delta` | `text_delta` → 追加并 `emit(Text)`；`thinking_delta` → 追加并 `emit(Reasoning)`；`signature_delta` → 追加签名；`input_json_delta` → 拼工具参数 JSON 字符串；增量类型和块类型对不上直接报错 |
| `message_delta` | 记录 `stop_reason`，合并 `usage`（`output_tokens`） |
| `message_stop` | `done = true`，`read_sse` 停止读取 |
| `ping`、`content_block_stop`、未知类型 | 忽略（协议的版本策略允许新增事件类型） |
| `error` | `overloaded_error`/`api_error` → `StreamInterrupted`（Agent 自动重试）；其余直接报错 |

多个文本块（例如“我先看看 → 工具调用 → 再说一句”）之间插入 `\n\n`，实时显示和最终 `content` 一致，否则两句话会粘在一起。

`complete()` 的完整性规则与 OpenAI 路径逐条对应：

```text
没收到 message_stop 且没有 stop_reason → StreamInterrupted（干净断开，可重试）
没收到 message_stop                    → 报错，不执行工具
stop_reason = max_tokens               → OutputTruncated（压缩逻辑据此缩小请求重试）
stop_reason = model_context_window_exceeded / refusal / pause_turn / 其它 → 报错
stop_reason ∈ {end_turn, stop_sequence, tool_use} → 成功
stop_reason = tool_use ⇒ 至少一个工具，且每个工具有 id 和 name
```

非流式响应（`streaming = false`，或服务端忽略 `stream: true` 返回普通 JSON）走 `Accumulator::from_response`：把 `content` 数组逐块喂给同一个 `start_block`，再走同一个 `complete()`，规则不会分叉。

**usage 归一化**：`normalize_usage` 保留原字段，并补上 Runtime 读取的 `prompt_tokens = input_tokens + cache_read_input_tokens + cache_creation_input_tokens`、`completion_tokens`、`total_tokens`。Anthropic 的 `input_tokens` 不含缓存部分，不补的话上下文占用会被严重低估，压缩时机就错了。

### 4.8 思考块回放与跨协议隔离

开着思考做工具调用时，Messages API 要求下一轮请求把上一轮的思考块（含 `signature`）原样带回，否则返回 400。数据流：

```mermaid
flowchart LR
  S["thinking_delta / signature_delta"] -->|"emit(Reasoning)"| UI["界面：实时显示，正文开始后折叠"]
  S -->|"complete()"| X["Message.extra.anthropic_thinking = [块…]"]
  X -->|"本次开思考：convert_messages 放在 assistant content 最前"| A["Anthropic 请求"]
  X -->|"wire_messages 删除该键"| O["OpenAI 请求（永不发送）"]
  X -->|"Agent::switch_model 清空 extra"| C["切换模型"]
```

- 存在 `extra` 里，会话文件自然保存，恢复后照样能回放；
- 用的是独立的键 `anthropic_thinking`，而不是 `reasoning_content`：后者是 OpenAI 兼容厂商的回放字段，混用会让切到 DeepSeek 后把 Anthropic 签名发过去；
- `wire_messages` 无条件删除 `anthropic_thinking`，OpenAI 请求永远不会带它（测试 `openai_requests_never_carry_anthropic_thinking`）；
- 本次请求关了思考（例如压缩摘要）时不回放思考块，避免“思考关闭却带思考块”的兼容问题；
- F2 切换模型时 `Agent::switch_model` 原本就会清空所有 `extra`，Anthropic 签名不会泄漏给别的模型。

### 4.9 宿主改动

| 位置 | 改动 |
|---|---|
| `apps/mako/src/main.rs` | 所有命令改用 `Config::resolve(cli.config)`；`build_agent` 用 `provider::build`；`--config` 帮助文字说明新的加载顺序 |
| `mako providers` | 先打印用了哪个配置文件，每行多一列协议，非内置厂商标“自定义” |
| `mako init` | 新增 `--user` 写到 `~/.mako/config.toml`（自动建目录、不覆盖）；模板改为 `apps/mako/src/config_template.toml`：**全部注释掉**的示例 |
| `apps/mako/src/ui.rs` | F2 切换用 `provider::build`；自定义厂商自动出现在选择器里（`presets` 本来就遍历 `config.providers`） |

**为什么 `mako init` 的模板从“导出整份内置配置”改成“全注释示例”？** 合并语义下，文件里写出来的每个值都会覆盖内置值。导出整份内置配置等于把当前版本的默认模型、思考参数冻结在用户文件里，以后升级 Mako 也不会生效。全注释的文件等价于内置配置，用户只取消注释自己要改的部分。

凭证完全沿用原机制：Key 按 `厂商名|base_url` 存系统凭证库，环境变量优先（见 [credentials-model-switching](../../credentials-model-switching/04-engineering/technical-design.md)）。自定义厂商天然得到同样的隔离：改了 `base_url` 就要重新输入 Key，Key 不会被发到别的地址。

## 5. 设计决策与取舍

| 决策 | 采用 | 放弃的方案与原因 |
|---|---|---|
| 配置放哪 | 用户级 `~/.mako/config.toml`，`MAKO_HOME` 可改 | 工作区 `.mako/config.toml`：任何仓库都能借此把 Key 发到它指定的地址，工作区是不可信的一方；只用 `--config`：TUI 双击启动无法带参数 |
| 文件与内置的关系 | 按厂商逐字段合并，内置厂商始终保留 | 整表替换（旧行为）：加一个网关就丢掉六家内置；深合并 `extra_body`：会拼出用户看不到的参数组合 |
| 合并实现 | 内置配置序列化成 TOML 表 → 覆盖 → 反序列化 | 平行的 `Option` 覆盖结构：每加字段改两处，容易漏 |
| 支持哪些协议 | OpenAI Chat Completions + Anthropic Messages | OpenAI Responses、Gemini 原生：需求少，且兼容层大多已提供 Chat Completions；以后加只需一个新文件和 `build` 里一行 |
| 内部消息格式 | 保持 OpenAI 形状，协议层翻译 | 改成中立格式：牵动会话文件、压缩、JSONL 协议等几十处，且破坏旧会话 |
| 鉴权方式 | `auth_header` 选择头名；`authorization` 用 Bearer，其他头放裸 Key | 任意模板（如 `"Token {key}"`）：灵活但难以校验和脱敏，目前没有真实需求 |
| 固定请求头 | `headers` 允许，但禁止任何凭证头 | 完全不支持：网关常要求 `X-Title`、`anthropic-beta`；允许凭证头：Key 会被明文写进配置 |
| Anthropic 缓存 | 默认在 system 和最后一条消息加 `cache_control` | 不加：每轮全额计费；加开关：所有面向 Claude Code 的网关都接受，开关只增加配置面 |
| 配置文件出错 | 报错并给出文件路径，拒绝启动 | 静默回退内置：用户以为在用自己的网关，实际在用别家计费 |
| 用户目录 | 自己读 `HOME`/`USERPROFILE` | `dirs` crate：macOS 会落到 `~/Library/Application Support`，用户难找；多一个依赖 |

## 6. 边界与已知限制

- **必须有 Key**：本机不鉴权的服务（Ollama 等）也要设一个任意非空的环境变量。没有做“免 Key 厂商”，避免把“忘了设 Key”误判成“不需要 Key”。
- 只有一个用户配置文件，不和 `--config` 叠加：给了 `--config` 就不再读 `~/.mako/config.toml`。叠加多层配置的排查成本高于收益。
- 不能删除内置厂商（只能覆盖字段、改 `default_provider`）。
- `extra_body` 浅合并：覆盖内置厂商的 `extra_body` 时要写全。
- Anthropic 协议：只用到文本、图片、工具、思考；不支持服务端工具（web search tool 等）、PDF 文档块、引用、`pause_turn` 续写，遇到对应的 `stop_reason` 会报错而不是静默继续。
- Anthropic 的模型目录、上下文窗口没有内置表：用 `models` 和 `context_window` 配置；不配置时窗口按默认 128k 计算（偏保守，只会提前压缩）。
- `MAKO_HOME` 只影响配置文件位置；会话仍保存在工作区 `.mako/sessions/`，凭证仍在系统凭证库。

## 7. 测试

| 测试 | 覆盖 |
|---|---|
| `config.rs` `custom_provider_tests::user_file_merges_over_builtins_field_by_field` | 只改 `model` 时其他字段来自内置；未提及的内置厂商保留；新厂商加入；顶层未写字段取默认；全注释文件等于内置 |
| `…::new_providers_must_be_complete_and_well_named` | 新厂商缺字段、非法名字、未知协议、`providers` 不是表、字段拼写错误都报错且指明厂商 |
| `…::anthropic_endpoint_auth_and_header_rules` | `/v1/messages` 拼接与 `/v1` 兼容；默认鉴权头；凭证头、客户端管理的头、换行、非法名字、`auth_header` 冲突、覆盖 `system` 全部拒绝 |
| `…::anthropic_thinking_switch_and_output_limit` | `adaptive` 也能关；`max_completion_tokens` 换成 `max_tokens` |
| `…::serialized_builtins_do_not_mention_new_defaults` | 新字段不污染序列化结果；内置配置能往返 |
| `provider/anthropic.rs` `history_becomes_alternating_messages_with_system_tools_and_cache_marks` | system 提取、工具转换、工具结果与插话合并为一个 user 轮次、坏参数变 `{}`、缓存标记位置 |
| `…::thinking_blocks_are_replayed_only_when_thinking_is_on` | 开思考时回放带签名的思考块；摘要请求关思考、设上限、不带签名 |
| `…::images_become_base64_blocks` | data URL → base64 图片块 |
| `…::streamed_tool_use_keeps_thinking_with_signature_and_usage` | 思考/正文分别推送；`input_json_delta` 拼接；签名保存；usage 归一化与缓存命中率 |
| `…::incomplete_or_truncated_streams_never_yield_tools` | 缺 `message_stop`、中途断开（可重试类型）、`max_tokens`（截断类型）、过载错误（可重试）、请求错误（不可重试） |
| `…::separate_text_blocks_are_separated`、`non_streamed_response_is_parsed_with_the_same_rules`、`openai_requests_never_carry_anthropic_thinking` | 文本块分隔；非流式同规则；跨协议隔离 |
| `apps/mako/tests/custom_provider.rs` `anthropic_custom_provider_from_user_config_runs_a_tool_loop` | **真实二进制**、不带 `--config`，从 `MAKO_HOME` 读 Anthropic 厂商，对按真实格式发送 `event:`/`data:` 的假服务器跑完一个写文件工具循环；校验路径、`x-api-key`、`anthropic-version`、自定义头、无 `Authorization`、第二轮回放签名思考块和 `tool_result` |
| `…::openai_custom_provider_can_put_the_key_in_another_header` | OpenAI 协议 + `auth_header = "api-key"`，Key 不出现在 `Authorization` |
| `…::providers_command_lists_merged_configuration_and_init_writes_user_template` | `init --user` 生成、拒绝覆盖；全注释模板等于内置；`providers` 显示协议和“自定义”；坏文件报错并指明路径 |
| `apps/mako/tests/protocol.rs` 全部（未改断言） | 传输层重构后 OpenAI 路径行为不变：重试、脱敏、断流、非 SSE 回退、工具循环 |
| `scripts/acceptance_custom_provider.py` | 真实二进制 + PTY：TUI 不带 `--config` 默认用上自定义 Anthropic 厂商；思考折叠、工具执行、正文流式显示、缓存命中率 88%；F2 里自定义厂商的两个模型与内置厂商并列 |

运行：

```sh
cargo test --workspace
python3 -m venv /tmp/qa && /tmp/qa/bin/pip install pyte
cargo build --release -p mako
/tmp/qa/bin/python scripts/acceptance_custom_provider.py --binary target/release/mako
```

## 8. 延伸阅读

- [模型接入、流式输出与思考内容](../../model-provider/04-engineering/technical-design.md)：OpenAI 路径的 SSE 解析与完整性规则，本方案的 Anthropic 路径逐条对应
- [凭证与模型切换](../../credentials-model-switching/04-engineering/technical-design.md)：Key 按 `厂商|地址` 隔离、切换模型时清空 `extra`
- [提示词缓存命中率](../../cache-hit-rate/04-engineering/technical-design.md)：`cache_read_input_tokens` 的统计口径
- [按模型的上下文窗口](../../model-context-window/04-engineering/technical-design.md)：自定义厂商为什么要配 `context_window`
