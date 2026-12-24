# 模型接入、流式输出与思考内容：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，覆盖 provider 抽象、OpenAI 兼容协议、SSE 解析、思考内容、重试与超时、厂商配置 |
| v1.1 | 2026-12-24 | 更正协议数量、提示词缓存与断流重试的说明 |

## 1. 一句话结论

Mako 用一个 trait `ModelProvider` 抽象“给我消息和工具定义，还我一条 assistant 消息”，有两个实现：`OpenAiCompatible` 和 `AnthropicMessages`，由 `provider::build` 按配置里的 `protocol` 选择。新厂商通过**配置**（而不是代码）接入。本文讲抽象本身和 OpenAI 兼容路径，Anthropic 路径见 [custom-providers](../../custom-providers/04-engineering/technical-design.md)。流式输出用手写的 SSE 解析器 `Accumulator` 逐块拼出最终消息，同时把正文和思考内容分别实时推给界面。只有收到完整的 `[DONE]` 和合法的 `finish_reason` 才认为这一轮成功，否则**宁可报错也不执行半截工具调用**。

## 2. 要解决的问题

1. **多厂商**：国内主流厂商都提供 “OpenAI 兼容” 的 `/chat/completions` 接口，但细节各不相同（思考字段名、是否支持某些参数、模型列表）。
2. **流式体验**：思考 + 写大文件可能持续几分钟，用户需要看到实时输出，也需要看到模型“在想什么”。
3. **正确性**：流式下工具调用的参数是一段一段拼起来的 JSON 字符串，任何一块丢失都可能让 `write_file` 写进半个文件。
4. **思考内容回放**：Qwen 等推理模型要求下一轮请求原样带回上一轮的 `reasoning_content`（`preserve_thinking`），否则多轮工具调用中会“忘记”自己的推理。
5. **安全**：API Key 不能出现在错误信息、日志、会话文件中。

## 3. 架构

```mermaid
flowchart LR
  AGENT["Agent::model_loop"] -->|"complete_streaming(messages, tools, emit)"| TRAIT["trait ModelProvider"]
  TRAIT --> OAI["OpenAiCompatible"]
  OAI -->|"config.streaming = true"| STREAM["complete_stream()<br/>SSE 逐行解析"]
  OAI -->|"streaming = false 或服务端忽略 stream"| PLAIN["complete()<br/>整包 JSON"]
  STREAM --> ACC["Accumulator::event()<br/>拼正文 / 工具 / extra"]
  ACC -->|"StreamDelta::Text / Reasoning"| EMIT["emit 回调 → ProgressEvent"]
  ACC --> DONE["Accumulator::complete()<br/>完整性校验"]
  PLAIN --> PARSE["parse_completion()<br/>完整性校验"]
```

### 3.1 `ModelProvider` trait 的三层默认实现

位置：`crates/mako-sdk/src/provider.rs`

```rust
trait ModelProvider {
    async fn complete_streaming(&self, messages, tools, emit: Fn(StreamDelta)) -> Result<Completion>; // 默认调 ↓
    async fn complete_with_progress(&self, messages, tools, emit: Fn(&str)) -> Result<Completion>;    // 默认调 ↓
    async fn complete(&self, messages, tools) -> Result<Completion>;                                   // 必须实现
    fn supports_images(&self) -> bool { false }
}
```

这是一个“逐步增强”的设计：

- 写测试用的假 provider 或接入一个不支持流式的服务，只需实现 `complete`。
- 0.3 加入文本流式时新增了 `complete_with_progress`，默认退化为 `complete`，老实现不用改。
- 0.5 加入思考内容时新增了 `complete_streaming` 和 `StreamDelta::{Text, Reasoning}`，默认退化为 `complete_with_progress`（只报告正文）。

| 方案 | 取舍 |
|---|---|
| 默认方法链（采用） | 每次扩展能力都不破坏已有实现；Agent 只调用最强的那个方法 |
| 一个方法 + 能力标志位 | 调用方要写 if/else，容易漏 |
| 返回 `Stream<Item = Delta>` | 更“Rust 味”，但 trait 里返回异步流需要 `Pin<Box<dyn Stream>>`，测试和默认实现都更啰嗦；回调足够 |

`emit` 的类型 `&(dyn for<'text> Fn(StreamDelta<'text>) + Send + Sync)` 里有个 HRTB（`for<'text>`）：它表示回调能接受**任意生命周期**的借用字符串。这样 SDK 可以直接把解析缓冲区里的 `&str` 传出去，不需要每块都分配一个 `String`。

### 3.2 `OpenAiCompatible`

构造（`OpenAiCompatible::new`）时就校验配置和 Key，并建好 `reqwest::Client`：

- **`read_timeout` 而不是总超时**：长回答可能持续十几分钟但一直在发数据。`read_timeout` 是“两次读到数据之间”的间隔上限（默认 `timeout_secs = 180`），只有连接沉默才会超时。总超时会误杀正常的长回答。
- `connect_timeout(15s)`：连不上就快速失败。
- `redirect(Policy::none())`：不跟随重定向，防止 `Authorization` 头被带到别的域名。

请求体由 `request_body` 生成：`model`、`messages`（经 `wire_messages` 处理图片）、`tools`、`tool_choice: "auto"`，再合并配置里的 `extra_body`。`ProviderConfig::validate` 禁止 `extra_body` 覆盖 `model/messages/tools/tool_choice/stream/n`，避免配置把协议本身改坏。

## 4. 流式解析：`complete_stream` + `Accumulator`

位置：`crates/mako-sdk/src/provider/streaming.rs`

### 4.1 SSE 帧解析

SSE（Server-Sent Events）格式：每个事件由若干 `data: ...` 行组成，以空行结束。网络 chunk 的边界和行边界没有关系，所以代码维护一个 `pending` 字节缓冲：

1. 每收到一个 chunk 就追加到 `pending`。
2. 循环找 `\n`，取出完整的一行（按字节找，避免把 UTF-8 多字节字符切断后再解码）。
3. `data:` 行累积到 `event`；空行表示事件结束，交给 `acc.event()`。
4. `acc.done`（收到 `[DONE]`）后立即退出读取循环。

两个防御：

- 内存上限按**留在内存里的模型输出**（正文、思考、工具参数）计算，超过 16 MiB 报错；网络原始字节只有 256 MiB 的防失控上限。原因和数字见 [model-output-limits](../../model-output-limits/04-engineering/technical-design.md)。
- 如果响应头不是 `text/event-stream`（有的兼容服务忽略 `stream: true` 直接返回普通 JSON），就把整个 body 收集起来走 `parse_completion`。

### 4.2 `Accumulator::event`：一块数据做什么

| 字段 | 处理 |
|---|---|
| `[DONE]` | `done = true` |
| `error` | 直接报错（有的厂商在流中途返回错误对象） |
| `usage` | 记录（通常在最后一块） |
| `finish_reason` | 记录 |
| `delta.role` | 必须是 `assistant` |
| `delta.content` | **非空**才追加并 `emit(Text)` |
| `delta.tool_calls[]` | 按 `index` 放进 `BTreeMap`，把 `id`、`name`、`arguments` 片段分别 `push_str` 拼接；`index < 32` |
| 其它字段（如 `reasoning_content`、`reasoning`） | 字符串类型的按 key 拼接进 `extra`；`reasoning_content`/`reasoning` 额外 `emit(Reasoning)` |

**为什么工具调用用 `BTreeMap<index, ToolCall>`？** 流里每个工具调用由 `index` 标识，第一个片段带 `id` 和 `name`，后续片段只带 `arguments` 的一小段。多个工具调用可能交错出现。按 `index` 聚合、最后按 `index` 排序输出，正好还原模型给出的顺序。

### 4.3 Qwen 空 `content` 问题（0.5.1 修复）

通义千问在思考阶段的**每一块**都带 `"content": ""`。旧代码只要看到 `content` 字段就 `emit(Text(""))`，界面据此判断“正文开始了”，于是把思考内容切成了上百段折叠块。

修复分两层：

1. SDK：`delta["content"].as_str().filter(|t| !t.is_empty())`，空字符串不算正文。思考内容同理过滤空串。
2. TUI：在还没有正文时，忽略纯空白的文本片段（见 `crates/mako-tui/src/lib.rs` 的 `ModelTextDelta` 分支）。正文开始后保留空白，避免吞掉段落换行。

这个问题的教训被写进了工作偏好：**流式功能必须用模拟真实厂商格式的假 SSE 服务器 + 真实二进制 + PTY 验收**（`scripts/acceptance_qwen_reasoning.py`），并证明旧版本能复现问题。

### 4.4 `Accumulator::complete`：完整性校验

```text
必须收到 [DONE]                        → 否则 “模型流在 [DONE] 前中断，未执行本轮工具”
必须有 finish_reason                   → 否则报错
finish_reason ∈ {stop, tool_calls}     → length（被截断）、content_filter 等都报错
finish_reason = tool_calls ⇒ 至少一个工具
```

**这是整个 provider 最重要的安全设计。** 如果流在工具参数传到一半时断开，`arguments` 可能是 `{"path":"src/main.rs","content":"fn main() {`。这是合法的字符串，下游 JSON 解析会失败，但如果是 `edit_file` 的 `new_text` 被截断而 JSON 恰好闭合了呢？唯一可靠的判断依据是协议层的结束标志。`finish_reason = "length"` 同理：模型输出被截断，工具参数不可信。所以 Mako 选择**整轮作废**，错误信息提示“可增加输出上限或关闭思考后重试”。

| 方案 | 取舍 |
|---|---|
| 不完整就整轮报错（采用） | 绝不执行可能被截断的写操作；对话里也不会留下半截 assistant 消息 |
| 尽量解析能用的部分 | 体验“更顺滑”，但有静默写坏文件的风险 |
| 自动重发请求 | 可能重复消耗大量 token；网络问题通常需要用户介入。`/retry` 让用户决定 |

## 5. 思考内容的两条路

思考内容同时走两条路，目的不同：

```mermaid
flowchart LR
  R["delta.reasoning_content"] -->|"emit(Reasoning)"| UI["界面：实时显示，正文开始后折叠"]
  R -->|"拼进 extra"| MSG["Message.extra.reasoning_content"]
  MSG -->|"下一轮原样发回（flatten 序列化）"| API["厂商 API（preserve_thinking）"]
  MSG -->|"切换模型时清空"| CLEAR["Agent::switch_model"]
```

- **显示**：`ProgressEvent::ReasoningDelta`，TUI 实时追加到“思考中”区域，第一块正文到来时折叠（见 collapsible-tools 方案）。
- **回放**：`Message.extra` 用 `#[serde(flatten)]`，序列化时 `reasoning_content` 会作为顶层字段出现在请求里，就像厂商发来时那样。
- **不进入 UI 历史**：`TranscriptEntry` 只取 `content`，导出和 `/history` 不包含思考内容。

Qwen 的默认 `extra_body`（`crates/mako-sdk/src/config.rs` 的 `Config::default`）：

```json
{"enable_thinking": true, "preserve_thinking": true, "thinking_display": "summarized",
 "thinking_budget": 8192, "max_completion_tokens": 32768}
```

`thinking_display` 只有 Qwen4-Max 支持，Qwen3.x 收到会报错，所以 `ProviderConfig::omit_thinking_display` 在官方 Qwen 地址 + `qwen3.` 前缀模型时删掉它。这是“配置驱动但保留少量已知特判”的折中：特判集中在一个函数里，不散落在请求流程中。

## 6. 重试、错误与脱敏

`complete` 和 `complete_stream` 共享同一套策略：

- **最多 3 次尝试**，只对 HTTP 429 和 5xx 重试；等待时间优先用 `Retry-After` 头，否则指数退避 1s、2s，上限 30s。4xx（Key 错误、参数错误）重试没有意义，立即失败。
- provider 内部只在**还没开始读流**时重试（429/5xx）。开始解析 SSE 后连接断开，provider 不自己重试，而是返回有类型的错误 `StreamInterrupted`；由 Agent 主循环用同一份对话重发（最多 2 次），并发出 `model_retry` 事件让界面把半截内容放到一边。详见 [stream-resilience](../../stream-resilience/04-engineering/technical-design.md)。
- 错误信息经过 `redact()`：把 API Key 原文替换为 `[REDACTED]`；`reqwest` 错误用 `without_url()` 去掉 URL。错误体截断到 2000 字节。
- 响应体（非流式）也有 16 MiB 上限，即使服务器没有发 `Content-Length`。

## 7. 厂商与模型配置

`ProviderConfig`（`crates/mako-sdk/src/config.rs`）字段：

| 字段 | 说明 |
|---|---|
| `base_url` | 只允许 HTTPS，或本机 `http://localhost/127.0.0.1/[::1]`（方便本地假服务器和测试）；不能带用户名密码、query、fragment |
| `model` | 当前模型 ID |
| `models` | 模型选择器里额外展示的 ID（最多 100 个，ASCII 无空格） |
| `streaming` | 默认 true |
| `api_key_env` | 读取 Key 的环境变量名，如 `DASHSCOPE_API_KEY` |
| `extra_body` | 合并进请求体的厂商参数 |
| `vision_models` | 支持图片的模型列表；未设置时用内置列表 + 名称启发式（`-vl`、`vision`、`omni`） |

**官方模型目录按域名识别**（`official_model_choices`）：只有 `base_url` 的 host 确实是 `dashscope.aliyuncs.com` 等官方地址时，F2 选择器才会列出内置模型列表。为什么不按 provider 名字？因为用户可能把名为 `qwen` 的 provider 指向自建网关，那里未必有这些模型；用户配置了 `models` 时则完全以用户为准。测试 `all_official_catalogs_have_current_defaults_and_allow_custom_overrides` 专门覆盖了 `dashscope.aliyuncs.com.example.org` 这种“看起来像官方”的域名。

`Config` 用 `#[serde(deny_unknown_fields)]`：配置文件里写错字段名会直接报错，而不是被静默忽略后出现“为什么配置不生效”。

## 8. 边界与已知限制

- 内置实现 OpenAI Chat Completions 和 Anthropic Messages 两种协议（后者见 [custom-providers](../../custom-providers/04-engineering/technical-design.md)）；OpenAI Responses、Gemini 原生协议需要新的 `ModelProvider` 实现。HTTP 重试、限长、SSE 分帧已抽到 `provider/http.rs` 供各协议共用。
- OpenAI 兼容路径不做 prompt cache 控制，依赖厂商的自动缓存；Anthropic 路径会加 `cache_control` 标记。
- 不做多候选（`n` 被禁止覆盖）。
- 流中途断开时，SDK 只返回可识别的 `StreamInterrupted` 错误，不续传已收到的部分。由 Agent 用相同的对话整轮重试，见 [stream-resilience](../../stream-resilience/04-engineering/technical-design.md)。
- `usage` 字段原样保存为 `serde_json::Value`，不同厂商结构不同，上层只读取 `prompt_tokens`。

## 9. 测试

| 测试 | 覆盖 |
|---|---|
| `provider/streaming.rs` 内 `fragments_preserve_tools_and_thinking_but_incomplete_stream_cannot_execute` | 工具参数分片拼接；没有 `[DONE]` 时拒绝完成 |
| `reasoning_is_streamed_separately_and_still_kept_for_replay` | Qwen 风格空 `content`；思考单独推送且保留在 `extra` |
| `provider.rs` 内 `image_tests` | 图片转 content parts、非视觉模型占位、旧图省略 |
| `config.rs` 内 `context_budget_tests` | 官方目录识别、自定义网关、旧配置兼容 |
| `scripts/acceptance_qwen_reasoning.py` | 假 SSE 服务器按 Qwen 真实格式发送，真实二进制 + PTY 检查思考只折叠成一块 |
| `scripts/smoke_real_model.py` | 真实厂商冒烟（需要 Key，见 real-model-smoke 方案） |

## 10. 延伸阅读

- [Agent 主循环](../../agent-loop/04-engineering/technical-design.md)：provider 在循环中的调用位置
- [图片输入](../../image-input/04-engineering/technical-design.md)：`wire_messages` 的细节
- [凭证与模型切换](../../credentials-model-switching/04-engineering/technical-design.md)：Key 从哪里来、切换模型时发生什么
- [工具折叠与思考显示](../../collapsible-tools/04-engineering/technical-design.md)：思考内容在 TUI 的呈现
