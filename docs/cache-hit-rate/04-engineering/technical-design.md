# 提示词缓存命中率（状态栏与 /context）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-14 | 初版：解析各厂商缓存字段（`PromptCache`）、流式请求带 `stream_options.include_usage`、会话累计（`CacheStats`）、状态栏 `缓存 N%`、`/context` 新增“提示词缓存”一节 |

## 1. 结论

让用户看到“这次请求有多少输入是走缓存的”：

1. **状态栏**：上下文占用后面追加 `缓存 67%`，表示上一次模型请求的输入中有 67% 命中了厂商的提示词缓存。厂商没报告缓存字段时不显示（不会误显示成 0%）。
2. **`/context`**：新增“提示词缓存”一节，显示上次请求的 `命中 / 总输入 token（百分比）`、新写入缓存的 token 数，以及本会话累计（按 token 加权）的命中率和上报次数。
3. **流式请求现在会带 `stream_options: {"include_usage": true}`**。不带它，DashScope（Qwen）、Kimi 等 OpenAI 兼容服务在流式模式下根本不返回 usage，命中率无从谈起。这个改动顺带修好了另外两处依赖 usage 的功能：流式模式下状态栏的上下文占用终于能用厂商真实的 `prompt_tokens`，`/goal --tokens` 预算也终于能生效（2026-12-13 评审里的问题）。

一句话：**在 SDK 层把各家不同名字的缓存字段归一成 `PromptCache`，在 Runtime 层累计成 `CacheStats` 挂到已有的 `ContextUsage` 上，TUI 和 `serve` 协议沿用上下文占用那条事件通路显示。**

## 2. 问题

### 2.1 为什么要看缓存命中率

Coding Agent 的请求有一个非常鲜明的特点：**每一轮都把整段对话重新发一遍**。第 N 轮请求 = system 提示 + 工具定义 + 前 N-1 轮的所有消息 + 新内容。所以输入 token 会越来越大，但其中绝大部分和上一轮**完全相同**。

各家厂商都提供“前缀缓存”（Prefix / Context Cache）：如果这次请求的开头和最近某次请求的开头逐 token 相同，这段相同的前缀就不用重新计算，价格通常只有正常输入的 10%～20%，首 token 延迟也更低。

| 厂商 | 缓存方式 | 命中价格（相对正常输入） |
|---|---|---|
| DeepSeek | 自动（硬盘缓存），无需任何参数 | 约 1/10 |
| 阿里云百炼（Qwen） | 隐式缓存自动生效；显式缓存需在消息上加 `cache_control` | 隐式约 20%，显式约 10%（写入约 125%） |
| 智谱 GLM | 自动 | 见官方定价 |
| Kimi | 自动 | 见官方定价 |

所以对 Agent 来说，**命中率几乎直接决定了费用和速度**。命中率突然掉到 0% 通常意味着“前缀被改了”——例如压缩了上下文、切了计划模式，或者 system 提示里有一段每轮都在变的内容（见 6.3，这次就发现了一个）。没有这个指标，这类问题完全看不见。

### 2.2 难点

1. **各家字段名不同**，而且同一家也有新旧两套（见 4.1）。
2. **“没有字段”和“0% 命中”是两回事**。某些模型/厂商不报告缓存字段，如果当成 0% 显示，用户会误以为缓存失效。
3. **流式模式下默认拿不到 usage**。Mako 默认 `streaming = true`，但 OpenAI 兼容协议规定流式时只有请求里写了 `stream_options.include_usage = true` 才会在最后多发一个带 usage 的 chunk。Mako 之前没发这个参数，所以流式模式下 `Completion.usage` 一直是 `null`——这不只影响缓存，也让上下文占用只能估算、`/goal --tokens` 预算永远不触发。
4. **usage 在流里出现的位置不统一**：DeepSeek 把 usage 挂在带 `finish_reason` 的最后一个内容 chunk 上；DashScope/Kimi 单独发一个 `"choices": []` 的 chunk；旧版 Moonshot 放在 `choices[0].usage` 里。

## 3. 架构与数据流

### 3.1 组件关系

```
┌──────────────── mako-sdk ────────────────┐
│ provider/streaming.rs                    │
│   complete_stream(): 请求体加            │
│     stream_options.include_usage = true  │
│   Accumulator::event(): 记录 usage       │──► Completion { message, usage: Value }
│     （顶层 usage，或 choices[0].usage）    │
│                                          │
│ provider/cache.rs                        │
│   PromptCache::from_usage(&Value)        │◄── 纯函数：各家字段 → 统一结构
│     -> Option<PromptCache>               │
└──────────────────────────────────────────┘
                     │
┌──────────────── mako-runtime ────────────┐
│ agent.rs  model_loop()                   │
│   completion = provider.complete_streaming(...)
│   self.record_usage(&completion.usage)   │──► compaction.rs record_usage()
│   self.emit_context_usage(emit)          │       ├─ last_prompt（原有）
│                                          │       └─ self.cache.record(usage)（新增）
│ agent/usage.rs                           │
│   CacheStats { last, requests, 累计 }     │
│   ContextUsage { ..., cache: CacheStats }│──► ProgressEvent::ContextUsage / 快照 / context 命令
└──────────────────────────────────────────┘
                     │
┌──────────────── mako-tui ────────────────┐
│ lib.rs  cache_label() → 状态栏 “缓存 67%” │
│ commands.rs  cache_text() → /context 一节 │
└──────────────────────────────────────────┘
```

依赖方向和原来一样单向：TUI → Runtime → SDK。SDK 只负责“把厂商的 JSON 解释成数字”，不关心会话；Runtime 负责“在会话范围内累计”；TUI 只负责显示。

### 3.2 一次请求的时序

```
用户输入 ─► Agent::model_loop
             │
             ├─► OpenAiCompatible::complete_stream
             │     body = request_body(...)；body.stream = true
             │     body.stream_options 不存在 → 设为 {"include_usage": true}
             │     POST /chat/completions
             │     SSE: data: {choices:[{delta:...}], usage: null}   ← include_usage 后每块都有 usage:null
             │          data: {choices:[{delta:{}, finish_reason:"stop"}], usage: null}
             │          data: {choices:[], usage:{prompt_tokens:3019, prompt_tokens_details:{cached_tokens:2048}}}
             │          data: [DONE]
             │     Accumulator 记住最后一个非 null 的 usage
             │     → Completion { usage }
             │
             ├─► record_usage(&usage)
             │     last_prompt = prompt_tokens（上下文占用用）
             │     cache.record(usage)：
             │        last = PromptCache::from_usage(usage)      // Some{3019, 2048, 0}
             │        若 Some：requests += 1，累计三项 token
             │
             └─► emit_context_usage → ProgressEvent::ContextUsage { usage: ContextUsage { cache, ... } }
                    │
                    ├─► RuntimeHandle 更新快照 snapshot.context
                    └─► TUI 下一帧：状态栏 “上下文 3% · 3k/100k · 缓存 67%”
```

## 4. 关键代码路径

### 4.1 字段归一：`crates/mako-sdk/src/provider/cache.rs`

`PromptCache` 是“一次请求”的缓存数字：

```rust
pub struct PromptCache {
    pub prompt_tokens: u64,      // 这次请求的全部输入 token（命中 + 未命中）
    pub cached_tokens: u64,      // 其中命中缓存的
    pub cache_write_tokens: u64, // 新写入显式缓存的（没报告则 0）
}
```

`PromptCache::from_usage(&Value) -> Option<Self>` 按下面的优先级读字段（均于 2026-12-14 查阅官方文档确认）：

| 来源 | 命中字段 | 总输入 | 写入字段 |
|---|---|---|---|
| DeepSeek（[文档](https://api-docs.deepseek.com/zh-cn/api/create-chat-completion)） | `prompt_cache_hit_tokens` | `prompt_tokens`（= hit + miss）；没有时用 `hit + prompt_cache_miss_tokens` | — |
| OpenAI 兼容：百炼 Qwen（[文档](https://help.aliyun.com/zh/model-studio/context-cache)）、智谱 GLM（[文档](https://docs.bigmodel.cn/cn/guide/capabilities/cache)）、Kimi（[文档](https://platform.kimi.com/docs/api/chat)） | `prompt_tokens_details.cached_tokens` | `prompt_tokens` | 百炼显式缓存 `prompt_tokens_details.cache_creation_input_tokens`；Kimi `prompt_tokens_details.cache_write_tokens` |
| 旧版 Kimi | 顶层 `cached_tokens` | `prompt_tokens` | — |
| Anthropic 风格（部分兼容网关） | `cache_read_input_tokens` | `input_tokens + cache_read + cache_creation`（`input_tokens` 不含缓存部分） | `cache_creation_input_tokens` |

几个刻意的细节：

- **命中字段一个都没有 → 返回 `None`**。这是“未知”，不是 0%。只有 `prompt_tokens` 而没有任何缓存字段的 usage（很多模型就是这样）也返回 `None`。
- **总输入为 0 → `None`**，避免除零和无意义的 0%。
- **字段类型不是整数（例如字符串 `"10"`）→ 视为没有**。不猜测、不解析字符串。
- **`cached_tokens` 被截断到不超过 `prompt_tokens`**，防止厂商数据异常时出现 >100%。
- `hit_percent()` 向下取整，所以显示 100% 一定表示全部命中。

### 4.2 流式请求带 `include_usage`：`crates/mako-sdk/src/provider/streaming.rs`

`OpenAiCompatible::complete_stream()` 在设置 `stream = true` 之后：

```rust
if body.get("stream_options").is_none() {
    body["stream_options"] = json!({"include_usage": true});
}
```

先判断“是否已存在”，是因为 `request_body()` 已经把用户配置里的 `extra_body` 合并进来了。如果某个兼容服务不接受这个参数，用户可以在配置里写 `extra_body.stream_options = { include_usage = false }` 覆盖它。

`Accumulator::event()` 的 usage 处理：

1. 顶层 `usage` 非 null 就记下（覆盖之前的）。因为 `include_usage` 后每块都有 `"usage": null`，所以只认非 null 的值。
2. `choices` 为空数组时直接返回——但第 1 步已经在返回前执行，所以 DashScope/Kimi 那种“只有 usage 的尾块”能被记录。
3. 新增：如果还没记到顶层 usage，而 `choices[0].usage` 非 null（旧版 Moonshot），也记下。

非流式路径 `parse_completion()` 本来就读取顶层 `usage`，无需改动。

### 4.3 会话累计：`crates/mako-runtime/src/agent/usage.rs`

```rust
pub struct CacheStats {
    pub last: Option<PromptCache>, // 最近一次请求；没报告缓存字段时为 None
    pub requests: usize,           // 报告过缓存字段的请求数
    pub prompt_tokens: u64,        // 这些请求的输入 token 总和
    pub cached_tokens: u64,        // 命中总和
    pub cache_write_tokens: u64,   // 写入总和
}
```

- `CacheStats::record(&Value)`：每次模型返回调用一次。`last` **总是被覆盖**（包括覆盖成 `None`），累计值只在有报告时增加。这样“最近一次没报告”会让状态栏的标签消失，而不是一直显示一个过时的数字。
- `session_percent()`：`cached_tokens * 100 / prompt_tokens`，**按 token 加权**；从未报告过时返回 `None`。
- `ContextUsage` 新增字段 `cache: CacheStats`；`Agent::context_usage()` 直接拷贝 `self.cache`（它是 `Copy`，没有额外开销）。

`Agent` 新增私有字段 `cache: CacheStats`（`crates/mako-runtime/src/agent.rs`）。三个地方要照顾到：

| 位置 | 做什么 |
|---|---|
| `Agent::new()`（`agent.rs`）、`child_agent()`（`agent/extensions.rs`） | 初始化为默认值 |
| `record_usage()`（`agent/compaction.rs`） | 在原有记录 `last_prompt` 之后调用 `self.cache.record(usage)`；这是唯一的写入点，模型主循环 `model_loop()` 每次请求后都会调用它 |
| `reset_conversation_state()`（`agent/extensions.rs`） | `/new`、`/resume` 时清零：新对话的命中率不应该继承旧对话 |

上下文压缩**不**清零：压缩只是让下一次请求的前缀变了（所以下一次命中率会明显下降，这恰恰是用户应该看到的），累计统计仍然属于同一个会话。

### 4.4 事件通路（复用，无新增）

`ContextUsage` 已经有完整的通路（见 [context-usage](../../context-usage/04-engineering/technical-design.md)）：运行中由 `emit_context_usage()` 发 `ProgressEvent::ContextUsage`，`RuntimeHandle`（`control.rs`）把它存进快照 `snapshot.context`；空闲时 `/context` 和 `serve` 的 `context` 命令现算。缓存统计挂在 `ContextUsage` 上，所以**不需要新事件、新快照字段或新命令**，`serve` 协议的客户端会自动拿到 `usage.cache`（JSON 新增字段，`protocol_version` 不变，见 `docs/runtime-protocol.md`）。

### 4.5 显示：`crates/mako-tui/src/lib.rs`、`commands.rs`

- `cache_label(&CacheStats) -> Option<String>`：`last` 为 `Some` 时返回 `缓存 N%`。`View::draw` 在上下文占用标签后面追加 ` · 缓存 N%`（绿色）。状态栏宽度不够时，原有逻辑会先截短工作区路径，所以这个标签不会被挤掉。
- `cache_text(&CacheStats) -> String`：`/context` 弹窗中的一节，放在“分项（估算）”之后、“最大的工具结果”之前：

```
## 提示词缓存

上次请求　命中 2048 / 3019 token（67%），新写入缓存 400
本会话累计　命中 2048 / 5019 token（40%），2 次请求
累计写入缓存　400
```

从未报告过时显示“厂商尚未报告缓存命中（部分厂商或模型不返回缓存字段）。”；有过报告但最近一次没有时，“上次请求”一行显示“厂商未报告缓存字段”。

## 5. 决策与取舍

### 5.1 字段解析放在 SDK，而不是 Runtime 或 TUI

| 方案 | 问题 |
|---|---|
| TUI 直接读 `usage` JSON | TUI 拿不到原始 usage（只拿到 `ContextUsage`）；而且 `serve` 协议的 GUI 客户端要重复实现一遍 |
| Runtime 里解析 | 能用，但“某厂商字段叫什么”是协议知识，属于 SDK 的职责；以后加原生 Anthropic provider 时，解析逻辑应该和它放在一起 |
| **SDK `PromptCache::from_usage`（选用）** | 纯函数、无状态、容易单测；Runtime 只做累计 |

另一个选择是在 `Completion` 上加一个强类型 `usage` 结构体，把 `Value` 替换掉。没有这样做：`Completion.usage: Value` 被 `RunResult.usage`、`run --json` 输出、`/goal` 的 token 预算等多处使用，换类型改动面大，而且会丢掉厂商的其它字段（例如 `reasoning_tokens`）。保留原始 `Value`，按需解析，是改动最小的做法。

### 5.2 默认发送 `include_usage`，而不是按厂商开关

| 方案 | 问题 |
|---|---|
| 不发，只在非流式模式显示 | 默认配置是流式，等于功能默认不可用 |
| 按厂商白名单发送 | 要维护列表；用户自定义的兼容服务也拿不到 |
| 出错时自动去掉参数重试 | 实现复杂，还会让每次请求在不兼容服务上多一次往返 |
| **默认发送，可用 `extra_body.stream_options` 覆盖（选用）** | 五家预设厂商（百炼、DeepSeek、智谱、Kimi、MiniMax）都是 OpenAI 兼容接口；DeepSeek 和 Kimi 的文档明确支持该参数，OpenAI 兼容服务普遍会忽略不认识的参数。万一遇到严格校验的服务，有一行配置的退路 |

额外收益（这也是选择“默认发送”的重要原因）：流式模式下的 `prompt_tokens` 从此可用，上下文占用不再只是“字节 ÷ 3”的估算，`/goal --tokens` 预算也能真正生效。

### 5.3 状态栏显示“上次请求”，`/context` 再显示累计

| 状态栏显示什么 | 问题 |
|---|---|
| 会话累计命中率 | 变化很慢：长会话里一次缓存失效几乎看不出来，失去“报警”作用 |
| 两个都显示 | 状态栏太挤（它已经有路径、权限、阶段、上下文占用） |
| **上次请求（选用）** | 最能反映“当前前缀是否稳定”；累计值放在 `/context` 里看 |

累计值按 **token 加权**，而不是对每次请求的百分比取平均：一个 100 token 的小请求 0% 命中，不应该和一个 50k token 的大请求 95% 命中平分秋色。token 加权的结果等于“实际省下的输入比例”，和账单直接对应。

### 5.4 “未知”与“0%”分开

`PromptCache::from_usage` 返回 `Option`，`CacheStats.last` 也是 `Option`。被否决的方案是“没有字段就当 0”，因为这会让不报告缓存字段的模型永远显示 `缓存 0%`，用户会以为缓存坏了。

### 5.5 只统计主代理自己的请求

子代理（`delegate()`）和团队成员都是独立的 `Agent`，各有自己的 `CacheStats`，不汇总到主代理。原因：它们的 system 提示和对话完全不同，是另一条缓存前缀；混在一起会让“当前对话的命中率”失去意义。压缩时的摘要请求也不计入（它走的是一次性的独立请求）。

## 6. 限制

1. **数字完全来自厂商**。厂商不报告（某些模型、某些区域、某些兼容网关）就显示“未报告”；厂商报告错了 Mako 也无法发现。MiniMax 的缓存字段未在官方文档中查到明确说明，如果它用的是上表中的某种字段名就能显示，否则不显示。
2. **不计算金额**。各家命中价、写入价不同且经常调整，和[上下文占用](../../context-usage/04-engineering/technical-design.md)一样，金额后续单独做。
3. **发现的一个影响命中率的问题（本次不改）**：待办清单写在 system 提示（第 0 条消息）里，`update_todos` 之后会调用 `refresh_system()` 立即重写它（`agent.rs` 的工具分支，见 `planning_prompt()`）。前缀缓存要求从第一个 token 起逐字相同，所以**每次更新待办清单后的下一次请求几乎整段都无法命中缓存**。切换计划模式等改变工具定义或 system 提示的操作同理，只是频率低得多。待办清单这一处可以考虑改为“system 提示保持不变，把最新清单作为对话末尾的一条消息”，有了命中率指标后可以量化收益再决定，单独做。
4. **会话累计不持久化**。`/resume` 恢复的会话从零开始统计；进程重启后也从零开始。它是运行时状态，和 `last_prompt` 一样。
5. 显式缓存（百炼 `cache_control`）Mako 目前不会主动标记，所以通常只会看到隐式缓存的命中；写入量一栏为将来支持显式缓存预留，厂商报告了就会显示。

## 7. 测试

测试名就是需求清单：

| 测试 | 位置 | 验证什么 |
|---|---|---|
| `deepseek_hit_and_miss_fields` | `mako-sdk/src/provider/cache.rs` | DeepSeek 字段；没有 `prompt_tokens` 时用 hit + miss |
| `openai_compatible_details` | 同上 | 百炼文档里的示例（3019/2048 → 67%）、显式缓存写入、Kimi `cache_write_tokens`、旧版 Kimi 顶层字段 |
| `anthropic_style_counts_cache_outside_input` | 同上 | `input_tokens` 不含缓存部分时的总数计算 |
| `missing_cache_fields_mean_unknown` | 同上 | null、无缓存字段、无总数、总数为 0、类型错误都返回 `None` |
| `cached_never_exceeds_prompt` | 同上 | 异常数据不会出现 >100% |
| `usage_arrives_in_a_trailing_chunk_without_choices` | `mako-sdk/src/provider/streaming.rs` | `usage: null` 的普通块 + `choices: []` 尾块；旧版 Moonshot 的 `choices[0].usage` |
| `streamed_http_fragments_emit_only_visible_text_and_preserve_tools_and_cipher`（新增断言） | `apps/mako/tests/protocol.rs` | 真实 HTTP 流式请求体里带 `stream_options.include_usage = true` |
| `cache_hits_accumulate_and_reset_with_the_conversation` | `mako-runtime/tests/context_usage.rs` | 三次请求（DeepSeek 风格 0%、无字段、OpenAI 风格 85%）的事件序列为 `[Some(0), None, Some(85)]`；累计 1024/2200 = 46%；`/new` 后清零 |
| `cache_label_shows_last_request_only_when_reported` | `mako-tui/src/lib.rs` | 没有报告时状态栏不显示；有报告时显示 `缓存 85%` |
| `context_popup_reports_cache_hits` | 同上 | `/context` 一节的文字，包括写入量和“厂商未报告缓存字段” |
| `context_popup_lists_largest_results`（新增断言） | 同上 | 从未报告时的提示文字 |

**PTY 验收**：`scripts/acceptance_cache_hit_rate.py` 启动一个本机 SSE 假服务器，按真实厂商的格式发流（**只有请求里带 `include_usage` 才返回 usage**，和真实服务一致），在伪终端里运行真实的 `mako` 二进制：

1. 第一次请求按 DeepSeek 格式（usage 挂在带 `finish_reason` 的块上，hit 0 / miss 2000）；
2. 第二次按百炼格式（单独的 `choices: []` 尾块，3019/2048）→ 状态栏出现 `缓存 67%`；`/context` 显示“上次请求 2048/3019（67%）”和“本会话累计 2048/5019（40%），2 次请求”；
3. 第三次请求的 usage 没有缓存字段 → 状态栏的缓存标签消失，`/context` 的“上次请求”显示“厂商未报告缓存字段”，累计保持不变。

对照：用改动前的 `main` 构建的二进制运行同一个脚本，在第 2 步超时失败——状态栏只有 `上下文 2% · 2k/100k`（估算值），因为旧版本不发送 `include_usage`，假服务器（和真实厂商一样）不返回 usage。

运行：

```bash
cargo build --release -p mako
python3 -m venv work/qa-venv && work/qa-venv/bin/pip install pyte
work/qa-venv/bin/python scripts/acceptance_cache_hit_rate.py --binary target/release/mako
```
