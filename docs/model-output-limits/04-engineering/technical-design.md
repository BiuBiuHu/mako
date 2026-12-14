# 模型输出上限：长回复与压缩摘要

## 1. 一句话结论

Mako 对单次模型回复有两类上限：一类是 Mako 自己为保护内存设的**字节上限**，一类是厂商对每次请求设的**输出 token 上限**（`max_tokens`，超过时 `finish_reason` 为 `length`）。这次修复做了四件事：

1. 字节上限从"网络上收到的原始 SSE 字节"改为"真正留在内存里的模型输出"（正文 + 思考 + 工具参数），原始字节只保留一个很宽的防失控上限。
2. 内置 DeepSeek 默认发送 `max_tokens = 131072`，不再使用 DeepSeek 开思考时 64K 的默认输出上限。
3. 上下文压缩的摘要请求关闭思考，并自带 32,768 的输出上限。
4. 摘要仍被 `length` 截断时，缩小范围自动重试一次；`length` 变成一个有类型的错误 `OutputTruncated`，调用方可以识别。

## 2. 要解决的问题

用户用 `deepseek-flash`（默认开思考，官方最大输出 384K token）时遇到两个错误。

### 2.1 "错误：模型响应超过 16 MiB"

让模型一次写完整个游戏时出现。原代码在 `streaming.rs` 里这样计数：

```rust
count += chunk.len();
ensure!(count <= 16 * 1024 * 1024, "模型响应超过 16 MiB");
```

`chunk` 是网络上收到的原始字节。流式响应里每个 token 都包在一个完整的 JSON 外壳里，例如 DeepSeek 的一块：

```
data: {"id":"0c6a…","object":"chat.completion.chunk","created":1765720000,"model":"deepseek-flash","system_fingerprint":"fp_…","choices":[{"index":0,"delta":{"content":"x"},"logprobs":null,"finish_reason":null}]}
```

实测（`scripts/acceptance_long_output.py` 里与 DeepSeek 同格式的块）：

| 块类型 | 一块的字节数 | 其中有效内容 |
|---|---|---|
| 正文 `content` | 294 | 1 个 token，约 1～4 字节 |
| 思考 `reasoning_content` | 326 | 同上 |
| 工具参数 `tool_calls[].function.arguments` | 343 | 同上 |

也就是说，原始字节是有效内容的 **50～100 倍**。16 MiB 原始字节大约只够 5～6 万个 token，而 DeepSeek 开思考时的默认输出上限正好是 64K token（思考也算在内）。写一个大文件时，思考 + 工具参数很容易走到 5 万 token 以上，于是在模型还没写完时就被 Mako 自己掐断了，而真正写出的代码可能只有一两百 KB。

### 2.2 "上下文压缩：生成摘要失败 … 模型未正常完成（length）"

对话太长时，Mako 让当前模型写一段摘要来替换旧历史（见 [context-compaction](../../context-compaction/04-engineering/technical-design.md)）。摘要请求走非流式 `complete()`，原来和普通请求用完全一样的请求体：

- 思考照常开着。要总结的历史越长，模型想得越久；思考 token 计入 `max_tokens`，摘要还没写完额度就用光了，`finish_reason` 是 `length`。
- `parse_completion` 把 `length` 当作普通错误，压缩直接失败，没有任何补救。

## 3. 架构与数据流

### 3.1 两类上限分别在哪里生效

```
模型服务 ──SSE 字节──▶ complete_stream 读循环
                         │  wire += chunk.len()      ≤ MAX_STREAM_WIRE_BYTES (256 MiB，只防失控)
                         │  pending + event          ≤ MAX_RESPONSE_BYTES   (单个事件缓冲)
                         ▼
                      Accumulator::event
                         │  kept += 正文/思考/工具参数/其他扩展字段的长度
                         │                           ≤ MAX_RESPONSE_BYTES (16 MiB，真正的内存上限)
                         ▼
                      Accumulator::complete
                         │  finish_reason == "length" ─▶ Err(OutputTruncated)
                         ▼
                      Completion
```

非流式 `complete_with_options` 仍然按响应体字节计数（这里外壳只有一层，字节数≈内容），上限同样是 `MAX_RESPONSE_BYTES`。

### 3.2 压缩摘要的时序

```
Agent::compact
  └─ cut_point()                       选出要摘要的范围 messages[1..cut]
  └─ Agent::summarize(messages, cut)
        第 1 次: complete_with_options(请求, 无工具,
                   RequestOptions{ disable_thinking: true, max_output_tokens: 32768 })
           ├─ Ok(摘要)                  → 返回 (摘要, cut)
           └─ Err(OutputTruncated)      → retry_cut(): 取 messages[1..cut] 中按字节约前一半的合法切点
        第 2 次: 同样的选项 + 提示"上次被截断，这次覆盖更少历史，控制在约 2000 词内"
           ├─ Ok(摘要)                  → 返回 (摘要, 更小的 cut)；后一半消息原样留在尾部
           └─ Err(..)                   → "缩小范围重试后摘要仍未完成，会话保持不变"
```

无论成功失败，会话只在拿到完整摘要之后才被替换，所以失败时会话保持原样（与原设计一致）。

## 4. 关键代码路径

### 4.1 `crates/mako-sdk/src/provider.rs`

- `MAX_RESPONSE_BYTES`（16 MiB）、`MAX_STREAM_WIRE_BYTES`（256 MiB）：两个常量，注释写明各自防什么。
- `OutputTruncated { streaming }`：实现 `std::error::Error`，经 `anyhow` 返回。调用方用 `error.downcast_ref::<OutputTruncated>()` 识别。显示文字保留原来的"模型未正常完成（length…）…可增加输出上限或关闭思考后重试"，因此原有界面提示和测试不受影响。
- `RequestOptions { disable_thinking, max_output_tokens }`：单次请求的调整。
- `ModelProvider::complete_with_options`：带默认实现（直接调 `complete`），所以测试里的各种假 provider 不用改。
- `OpenAiCompatible::request_body_with`：在合并 `extra_body` **之后**应用选项，所以选项能覆盖配置里开思考的参数。
- `parse_completion`：`length` 返回 `OutputTruncated`，其他非正常结束仍是原来的错误。

### 4.2 `crates/mako-sdk/src/provider/streaming.rs`

- `Accumulator.kept` 与 `Accumulator::keep()`：每追加一段正文、思考、工具 `id`/`name`/`arguments` 或其他扩展字段就累加长度并检查上限。超过时报"模型响应内容超过 16 MiB，已中止"。
- 读循环：`wire` 只和 `MAX_STREAM_WIRE_BYTES` 比；`pending.len() + event.len()` 限制单个未结束事件的大小（防止服务端发一行永远不换行的数据）；非 SSE 回退路径的 `all` 缓冲也按 `MAX_RESPONSE_BYTES` 限制。
- `Accumulator::complete`：`length` 返回 `OutputTruncated { streaming: true }`。

### 4.3 `crates/mako-sdk/src/config.rs`

- `DEEPSEEK_MAX_TOKENS = 131_072`，内置 `deepseek` provider 的 `extra_body` 默认带 `max_tokens`。
- `ProviderConfig::disable_thinking(body)`：按厂商官方文档关思考：

| 厂商 | 判断方式 | 做法 | 依据 |
|---|---|---|---|
| 通义千问（DashScope） | 官方 host，或配置里有 `enable_thinking` | `enable_thinking: false`，删掉 `thinking_budget`、`preserve_thinking`、`thinking_display` | [深度思考](https://help.aliyun.com/zh/model-studio/deep-thinking) |
| DeepSeek | host 为 `api.deepseek.com` | `thinking: {"type":"disabled"}`，删掉 `reasoning_effort`（`thinking` 优先级本来就更高，删掉更清楚） | [Thinking Mode](https://api-docs.deepseek.com/guides/thinking_mode) |
| Kimi K3 / MiniMax-M4 | 官方 host | 这两个模型**不能关思考**，传 `thinking` 会报错；改为 `reasoning_effort: "low"` | [Kimi](https://platform.kimi.ai/docs/guide/use-thinking-models)、[MiniMax](https://platform.minimax.cn/docs/api-reference/text-openai-api) |
| 智谱 GLM | — | 不改。默认模型 GLM-5.4（以及 5.3、5.3-flash）官方说明不能关思考 | [思考模式](https://docs.bigmodel.cn/cn/guide/capabilities/thinking-mode) |
| 其他自定义网关 | 配置里 `thinking.type == "enabled"` | 改成 `disabled`；没有已知开关时不动 | — |

- `ProviderConfig::set_max_output_tokens(body, n)`：配置里已经用 `max_completion_tokens`（Qwen、MiniMax 推荐的新字段）就改它，否则写 `max_tokens`，避免同一请求里出现两个互相矛盾的上限字段。

### 4.4 `crates/mako-runtime/src/agent/compaction.rs`

- `SUMMARY_MAX_OUTPUT_TOKENS = 32_768`、`SUMMARY_RETRY_NOTE`。
- `Agent::summarize()`：从 `compact()` 中拆出来的摘要逻辑，包含一次重试。
- `retry_cut()`：在 `messages[1..cut]` 里找按字节约一半处的合法切点（不能切在 `tool` 消息上，否则工具调用和结果会被拆开）。只有一轮可摘要时返回 `None`，不重试。

## 5. 设计决策与取舍

### 5.1 为什么按"留在内存里的内容"计数，而不是把原始字节上限调大

| 方案 | 问题 |
|---|---|
| A. 原始字节上限从 16 MiB 调到 128 MiB | 外壳大小随厂商变化（带 `usage:null`、`logprobs` 的会更大），总要猜一个倍数；而且这个数字本身没有意义：内存里留下的只是内容，外壳解析完就丢了 |
| B. 按模型最大输出 token 推算字节上限 | 要维护每个模型的最大输出表；自定义网关不知道值 |
| **C. 按实际保留的内容计数（采用）** | 上限的含义清楚：它就是这次回复在内存里最多占多少。384K token 的 UTF-8 最多约 2 MB，工具参数里的 JSON 转义最多再翻一倍，16 MiB 足够任何受支持模型的最大输出 |

原始字节仍保留一个 256 MiB 的宽上限，只用来防止一个永不结束的流（比如服务端故障时不停发空块）。DeepSeek 384K token 全部输出时原始字节约 100～130 MiB，不会碰到它。

### 5.2 为什么把 DeepSeek 默认 `max_tokens` 调到 131072

只修字节上限还不够：DeepSeek 开思考时默认 `max_tokens` 是 64K，思考也算在内。修完字节上限后，同样的长回复会改为在 64K token 处以 `length` 结束（"模型流未正常完成（length）"）。

选 131072 而不是官方上限 393216 的原因：

- 131072 是 DeepSeek 自己在 `reasoning_effort: "max"` 时的默认值，是厂商认为合理的"长回答"额度。
- 单次输出 384K token 按常见速度需要一小时以上，中途网络断开就全部白费；这种规模更适合分文件写。
- 只按实际生成的 token 计费，调高上限本身不增加费用。

用户在自己的配置里写 `extra_body.max_tokens` 可以覆盖它。

### 5.3 为什么摘要请求关思考，而不是只把输出上限调大

摘要是"按清单复述已知事实"，不需要推理；思考 token 却会和摘要共享输出额度，并且历史越长想得越多。只调大上限：费用和等待时间都随思考增长，而且对于不能关思考的模型，上限再大也可能被耗尽。所以两者都做：能关就关，不能关就降到最低档，同时给摘要自己的 32K 上限（正常摘要只有几千 token，余量留给关不掉思考的模型）。

为什么不用单独的"摘要模型"：原设计已经决定不增加第二套凭证和配置（见 context-compaction §4.6），这里保持一致。

### 5.4 为什么截断后"少压缩一些历史"，而不是"把历史截短再发"

| 方案 | 结果 |
|---|---|
| A. 同样的范围，丢掉中间旧消息再总结 | 被丢的消息从摘要里彻底消失（只剩归档） |
| **B. 只总结前一半，后一半原样留在尾部（采用）** | 不丢信息：前一半进入摘要，后一半保留原文。代价是这次释放的空间少一些；如果仍然超阈值，下一轮会再压缩一次（自动压缩每个任务最多 3 次，已有机制） |

只重试一次：第二次仍失败说明问题不在长度（例如模型本身输出异常），再重试只会浪费时间和费用。此时错误信息提示用 `/compact` 手动重试或换模型。

### 5.5 为什么 `length` 用有类型的错误

压缩需要区分"被截断"和"其他失败"（网络错误、空摘要）。如果比较错误字符串，任何措辞修改都会悄悄让重试失效。`OutputTruncated` 让这个判断在编译期就有保障，以后主循环也可以用它做"输出被截断时自动续写"。

## 6. 边界与已知限制

- **主对话的 `length` 仍然直接结束本轮**。被截断的回复可能带着不完整的工具参数，不能执行；自动续写需要单独设计（可以基于 `OutputTruncated`）。
- 自定义网关（非官方 host）只在配置显式写了 `thinking: {type: "enabled"}` 时才会关思考，Mako 不猜测第三方网关的参数格式。
- GLM 当前默认模型无法关思考，摘要只能依靠 32K 上限和重试。
- 单次回复的内容上限仍是 16 MiB；超过时报"模型响应内容超过 16 MiB，已中止"。正常模型不会达到。
- 会话文件本身有 16 MiB 的读取上限（`session.rs`），与本文无关，但一个会话里存了多个超大回复时会碰到。
- 与在审 PR 的关系：#35 把 DeepSeek 等模型的上下文预算提高到 1M，摘要请求要处理的历史会更长，更依赖本文的关思考和重试；#36 让流式请求带 `stream_options.include_usage`，DeepSeek 每块都多一个 `"usage":null`，外壳更大，说明不能按原始字节计数。

## 7. 测试

| 测试 | 覆盖的需求 |
|---|---|
| `provider::streaming::tests::limit_counts_kept_output_not_the_sse_envelope` | 20 MiB 的 DeepSeek 格式外壳不再报错；正文 + 思考 + 工具参数合计超过 16 MiB 时仍然报错 |
| `provider::streaming::tests::length_finish_is_a_typed_truncation` | 流式与非流式的 `length` 都是 `OutputTruncated`，文字仍含 `length` |
| `config::context_budget_tests::thinking_is_turned_off_with_each_providers_own_switch` | 各厂商关思考的方式、`max_tokens` 与 `max_completion_tokens` 的选择、自定义网关只在显式开启时被改 |
| `config::context_budget_tests::deepseek_preset_raises_its_output_limit` | 内置 DeepSeek 发送 `max_tokens = 131072` |
| `tests/compaction.rs::summary_request_turns_thinking_off_and_sets_its_own_output_limit` | 摘要请求带 `disable_thinking` 和 32768 |
| `tests/compaction.rs::truncated_summary_is_retried_once_over_less_history` | 截断后重试一次、范围更小、带"cut off"提示，后一半消息原样保留，会话合法 |
| `tests/compaction.rs::summary_truncated_twice_leaves_the_session_unchanged` | 两次都截断时报错且会话不变 |
| `tests/compaction.rs::single_turn_summary_that_is_truncated_is_not_retried` | 无法再切分时不重试 |

### 7.1 真实二进制 PTY 验收：`scripts/acceptance_long_output.py`

本地模拟服务按 DeepSeek 的真实格式发送（每块完整外壳、`reasoning_content` 与 `content: null`、工具参数分片），用真实 `mako tui` 在伪终端里跑三个场景：

| 场景 | 修复前（`--expect-bug`） | 修复后 |
|---|---|---|
| write：一次回复思考后用 `write_file` 写约 280 KB 的 game.html | 收到 16 MiB 时报"错误：模型响应超过 16 MiB"，文件没有写出 | 26.5 MiB 的 SSE 只携带 283 KB 内容，文件逐字节一致 |
| think：`/compact`，服务端在思考开启时返回 `length` | "上下文压缩：生成摘要失败，会话保持不变: 模型未正常完成（length）…"（与用户截图一致） | 摘要请求带 `thinking: disabled` 和 `max_tokens: 32768`，压缩成功 |
| retry：4 轮后 `/compact`，第一次摘要必定 `length` | 不重试，压缩失败 | 第一次覆盖 6097 字历史被截断，重试覆盖 4064 字后成功 |

运行：

```bash
python3 -m venv work/qa-venv && work/qa-venv/bin/pip install pyte
work/qa-venv/bin/python scripts/acceptance_long_output.py --binary target/release/mako
work/qa-venv/bin/python scripts/acceptance_long_output.py --binary <旧版 mako> --expect-bug
```
