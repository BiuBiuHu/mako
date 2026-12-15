# 给 Agent 加“缓存命中率”时，发现流式请求从来没拿到过 usage

> 对应修复：[PR #36](https://github.com/BiuBiuHu/mako/pull/36)（2026-12-14）
> 技术方案：[cache-hit-rate](../cache-hit-rate/04-engineering/technical-design.md)
> 关键词：前缀缓存、`stream_options.include_usage`、字段归一、“未知”不等于 0%、token 加权

## 1. 起点：一个看似简单的需求

需求是“在状态栏显示提示词缓存命中率”。听上去只是读一个字段、除一下、显示出来。

做下去才发现三件事：

1. 各家厂商的字段名都不一样；
2. 很多模型根本不报告这个字段，不能当成 0%；
3. **Mako 默认的流式模式下，一直就没拿到过 usage**。这才是这次最大的收获。

## 2. 为什么 Coding Agent 特别在乎缓存

Coding Agent 的请求有一个很鲜明的特点：**每一轮都把整段对话重新发一遍**。

```
第 N 轮请求 = system 提示 + 工具定义 + 前 N-1 轮的所有消息 + 新内容
```

输入 token 越来越大，但绝大部分和上一轮**逐字相同**。各家厂商都提供前缀缓存：这次请求的开头和最近某次请求逐 token 相同，这段前缀就不用重新计算，价格通常只有正常输入的 10%～20%，首 token 也更快。

| 厂商 | 缓存方式 | 命中价格（相对正常输入） |
|---|---|---|
| DeepSeek | 自动（硬盘缓存） | 约 1/10 |
| 阿里云百炼（Qwen） | 隐式自动；显式需加 `cache_control` | 隐式约 20%，显式约 10% |
| 智谱 GLM、Kimi | 自动 | 见官方定价 |

所以命中率几乎直接决定费用和速度。命中率突然掉到 0%，通常意味着“前缀被改了”。没有这个指标，这类问题完全看不见。

## 3. 排查：为什么拿不到数字

### 3.1 流式模式默认不返回 usage

OpenAI 兼容协议规定：流式请求只有写了

```json
"stream_options": {"include_usage": true}
```

才会在最后多发一个带 usage 的 chunk。Mako 默认 `streaming = true`，但之前从没发这个参数，所以流式模式下 `Completion.usage` **一直是 `null`**。

这个问题的影响远超“缓存命中率”：

- 状态栏的上下文占用只能用“字节 ÷ 3”估算，用不上厂商真实的 `prompt_tokens`；
- `/goal --tokens` 预算**永远不会触发**（前一天的全面评审里已经记下了这个问题，这次顺带修好）。

> 经验一：一个“永远是 null”的字段，不会报错，只会让依赖它的功能悄悄失效。加新功能时顺着数据往上游追一追，常能发现这种沉默的 bug。

### 3.2 usage 出现的位置也不统一

| 厂商 | usage 在哪 |
|---|---|
| DeepSeek | 挂在带 `finish_reason` 的最后一个内容 chunk 上 |
| DashScope（Qwen）、Kimi | 单独发一个 `"choices": []` 的尾块 |
| 旧版 Moonshot | 放在 `choices[0].usage` 里 |

而且开了 `include_usage` 后，**每一个**普通块都会带 `"usage": null`。所以累加器只能记“最后一个非 null 的 usage”。

### 3.3 字段名五花八门

| 来源 | 命中字段 | 总输入 |
|---|---|---|
| DeepSeek | `prompt_cache_hit_tokens` | `prompt_tokens`，没有时用 `hit + prompt_cache_miss_tokens` |
| 百炼、智谱、Kimi | `prompt_tokens_details.cached_tokens` | `prompt_tokens` |
| 旧版 Kimi | 顶层 `cached_tokens` | `prompt_tokens` |
| Anthropic 风格网关 | `cache_read_input_tokens` | `input_tokens + cache_read + cache_creation`（`input_tokens` 不含缓存部分） |

## 4. 方案：三层各管一件事

```
mako-sdk     PromptCache::from_usage(&Value) -> Option<PromptCache>   把厂商 JSON 解释成数字
mako-runtime CacheStats { last, requests, 累计 }                       在会话范围内累计
mako-tui     cache_label() / cache_text()                              只负责显示
```

依赖方向保持单向（TUI → Runtime → SDK）。

### 4.1 流式请求默认带 `include_usage`

`crates/mako-sdk/src/provider/streaming.rs`：

```rust
if body.get("stream_options").is_none() {
    body["stream_options"] = json!({"include_usage": true});
}
```

先判断“是否已存在”，是因为 `extra_body` 已经合并进来了。如果某个兼容服务不认这个参数，用户写一行 `extra_body.stream_options = { include_usage = false }` 就能关掉。

考虑过的其他方案：

| 方案 | 问题 |
|---|---|
| 不发，只在非流式时显示 | 默认是流式，等于功能默认不可用 |
| 按厂商白名单发 | 要维护列表，自定义兼容服务拿不到 |
| 出错时去掉参数重试 | 复杂，不兼容的服务每次多一次往返 |

### 4.2 字段归一放在 SDK，返回 `Option`

`PromptCache::from_usage` 是纯函数，容易单测。几个刻意的细节：

- 命中字段一个都没有 → `None`（**未知**，不是 0%）；
- 总输入为 0 → `None`，避免除零；
- 字段类型不是整数（比如字符串 `"10"`）→ 视为没有，不猜测；
- `cached_tokens` 截断到不超过 `prompt_tokens`，避免出现 >100%；
- `hit_percent()` 向下取整，所以显示 100% 一定表示全部命中。

为什么不把 `Completion.usage: Value` 换成强类型结构体？它被 `RunResult.usage`、`run --json`、`/goal` 等多处使用，改动面大，还会丢掉 `reasoning_tokens` 这类其他字段。保留原始 `Value`、按需解析，改动最小。

> 经验二：“没有数据”和“数据是 0”是两种状态。用 `Option` 表达出来，否则不报告缓存字段的模型会永远显示 `缓存 0%`，让用户以为缓存坏了。

### 4.3 状态栏看“上次”，`/context` 看“累计”

- 状态栏显示**上次请求**的命中率。累计值变化太慢，长会话里一次缓存失效几乎看不出来，失去报警作用。
- `/context` 里再显示会话累计，并且**按 token 加权**：一个 100 token 的小请求 0% 命中，不该和一个 50k token 的大请求 95% 命中平分秋色。按 token 加权的结果就是“实际省下的输入比例”，直接对应账单。

`CacheStats.last` 每次都会被覆盖，**包括覆盖成 `None`**。这样最近一次没报告时，状态栏标签会消失，而不是一直挂着一个过时的数字。

### 4.4 复用已有事件通路

缓存统计直接挂在已有的 `ContextUsage` 上，所以**不需要新事件、新快照字段或新命令**，`serve` 协议客户端自动拿到 `usage.cache`。

### 4.5 什么时候清零

- `/new`、`/resume`：清零，新对话不继承旧对话的命中率；
- 上下文压缩：**不**清零。压缩让下一次前缀变了，命中率会明显下降，这恰恰是用户该看到的；
- 子代理、队友：各自独立统计，不汇总到主代理，因为它们是另一条缓存前缀。

## 5. 顺带发现的问题（这次没改）

有了命中率这个视角，立刻发现了一个“前缀杀手”：**待办清单写在 system 提示里**。每次 `update_todos` 之后都会调用 `refresh_system()` 重写第 0 条消息。前缀缓存要求从第一个 token 起逐字相同，所以每次更新待办后的下一次请求几乎整段无法命中。

可能的改法是 system 提示保持不变，把最新清单作为对话末尾的一条消息。方案里建议先用新指标量化收益，再单独改。

> 经验三：可观测性不只是给用户看的，它会立刻帮你发现别的问题。

## 6. 验证

- 单测：字段解析 5 个、流式尾块 1 个、Runtime 累计与重置 1 个、TUI 2 个；协议测试断言真实 HTTP 请求体里带 `include_usage`。
- PTY 验收 `scripts/acceptance_cache_hit_rate.py`：本机 SSE 假服务器**和真实厂商一样，只有请求带 `include_usage` 才返回 usage**，依次发 DeepSeek 格式、百炼 `choices: []` 尾块格式、无缓存字段三种。新二进制状态栏出现 `缓存 67%`，`/context` 显示 `2048/3019（67%）` 与累计 `2048/5019（40%）`。
- 对照：用改动前的二进制跑同一脚本，第 2 步失败，状态栏只有估算的 `上下文 2%`。
- 没有在真实厂商 API 上跑过（云端无 Key）。

## 7. 可以带走的经验

1. 想读某个字段之前，先确认它真的会来。流式协议里很多东西默认是关的。
2. 多厂商差异收敛在一个纯函数里，上层只看统一结构。
3. 用 `Option` 区分“未知”和“0”。
4. 报警类指标显示“最近一次”，统计类指标显示“加权累计”。
5. 新指标上线后第一件事，是用它去审视现有设计。
