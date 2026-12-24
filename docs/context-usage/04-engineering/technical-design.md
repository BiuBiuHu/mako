# 上下文占用显示（状态栏与 /context）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-11 | 初版：`ContextUsage` 统计、状态栏百分比、`/context` 明细、`context_usage` 事件 |
| v1.0 | 2026-12-24 | 补充关键代码路径与测试对照 |

## 1. 结论

让用户随时知道“对话还剩多少空间”：

1. 状态栏常驻显示 `上下文 23% · 29k/128k`。接近自动压缩阈值（80%）时变为黄色。
2. `/context` 显示明细：system 提示、工具定义、各类消息（用户、助手、工具结果）分别占多少，最大的几条工具结果是哪些，以及距离自动压缩还有多少。
3. 运行时在每次模型返回后发出 `context_usage` 事件，所以运行中状态栏也会实时更新。

对标 Claude Code 的上下文指示和 `/context` 命令。

## 2. 背景与问题

上下文自动压缩（#7）已经上线，但对用户来说它是“黑箱”：

- 不知道离压缩还有多远，也就无法判断是该先 `/compact`、`/new`，还是继续当前任务。
- 压缩发生时会感到意外：“刚才说的内容怎么变成摘要了？”
- 对话变慢、费用变高时，看不出是哪部分占了空间。通常是少数几个很大的工具结果（例如读了一个大文件），但用户无从得知。

## 3. 目标与非目标

**目标**

1. 空闲和运行中都能看到占用百分比。
2. 明细能指出“大头”在哪里，帮助用户决定是否 `/compact`。
3. 数字尽量准确：优先使用厂商返回的真实 prompt token 数。
4. 不增加模型调用，也不显著增加 CPU 开销。

**非目标**

- 精确的分词计数：各家国产模型的分词器不同且多数没有公开，内置分词器既不准确又会增加体积。见 4.1。
- 按金额计算费用：不同厂商价格不同，而且经常变化，后续单独做。

## 4. 关键决策与理由

### 4.1 估算方式与压缩逻辑完全一致

| 方案 | 问题 |
|---|---|
| 内置 tiktoken 等分词器 | 只对 OpenAI 系模型准确，对 Qwen、DeepSeek、GLM 等仍是估算；还会增加数 MB 体积 |
| 每次调用厂商的计数接口 | 多数国产厂商没有这类接口，而且会增加延迟和费用 |
| **复用压缩模块的 `estimated_tokens`（选用）** | 厂商返回过 `prompt_tokens` 时以它为准，再加上之后新增消息的估算（字节 ÷ 3）；状态栏显示的数字和触发自动压缩用的数字是同一个 |

关键在于“同一个数字”：用户看到 79% 时，下一步就可能触发压缩，不会出现“显示 60% 却压缩了”的困惑。明细里各分类之和只是估算值，会标注“估算”，并单独显示“厂商上次报告”的数字。

### 4.2 工具定义的计算抽成一个函数

每次调用模型时实际发送的工具定义，取决于审批模式、子代理白名单、扩展、计划模式和规划工具，原来这段逻辑写在 `run_inner` 里。`/context` 要统计同一份定义，所以把它抽成 `tool_definitions()`，运行和统计共用。这样统计结果不会因为两处代码不同步而算错。

### 4.3 运行中靠事件更新，空闲时直接计算

任务运行时 Agent 被执行任务占用，宿主无法直接读取。所以：

- 运行中：Agent 在每次模型返回、以及每次压缩之后，发出 `ProgressEvent::ContextUsage { usage }`。RuntimeHandle 把它写进快照的 `context` 字段，状态栏读取快照即可。
- 空闲时：`/context` 和快照刷新直接锁住 Agent 计算最新值。新建、恢复会话以及切换模型之后也会刷新快照。

### 4.4 明细列出最大的工具结果

上下文膨胀的头号原因是大的工具结果。明细会列出最大的 5 条工具结果：工具名、参数摘要（例如路径或命令）和估算 token 数。用户一眼就能看出“读了一个 3 万 token 的 lock 文件”，然后决定 `/compact`。

### 4.5 颜色提示

占用不到 60% 时使用默认颜色；60% 到 80% 之间（接近压缩阈值）显示黄色；达到 80% 以上（下一步会压缩）显示红色。只在状态栏的上下文这一段着色，不影响其他内容。

## 5. 详细设计

### 5.1 数据结构

```rust
pub struct ContextUsage {
    pub estimated_tokens: usize,         // 与压缩判断相同的数字
    pub max_tokens: usize,               // max_context_tokens
    pub compact_at: usize,               // 80% 阈值
    pub provider_prompt_tokens: Option<usize>, // 厂商上次报告
    pub system_tokens: usize,            // 以下为分项估算
    pub tool_definition_tokens: usize,
    pub user_tokens: usize,
    pub assistant_tokens: usize,
    pub tool_result_tokens: usize,
    pub messages: usize,
    pub largest_tool_results: Vec<ToolResultSize>, // 最多 5 条
}
pub struct ToolResultSize { pub name: String, pub summary: String, pub tokens: usize }
```

### 5.2 接口

- `Agent::context_usage() -> Result<ContextUsage>`。
- `RuntimeHandle::context_usage().await`：空闲时计算并刷新快照；运行中返回快照里的最近值。
- `RuntimeSnapshot.context: Option<ContextUsage>`（`#[serde(default)]`）。
- 协议：新增 `context` 命令，返回 `{"type":"context","usage":{...}}`；新增 `progress/context_usage` 事件。`protocol_version` 不变。

### 5.3 TUI

- 状态栏第二行末尾显示 `上下文 23% · 29k/128k`，并按 4.5 着色。
- 新增本地命令 `/context`，在弹窗中显示明细。

## 6. 风险与应对

| 风险 | 应对 |
|---|---|
| 估算与厂商实际计数有偏差 | 优先使用厂商数字；明细标注“估算”；压缩阈值留有 20% 余量 |
| 每次模型返回都序列化整个会话，增加开销 | 与压缩判断本来就需要的计算相同；10 万 token 级别的会话序列化只需毫秒级 |
| 快照变大 | `ContextUsage` 只有十几个数字和最多 5 条摘要 |

## 7. 关键代码路径

| 位置 | 函数 | 做什么 |
|---|---|---|
| `crates/mako-runtime/src/agent/usage.rs` | `Agent::context_usage` | 按消息角色分别估算，汇总成 `ContextUsage`。总数直接调用压缩模块的 `estimated_tokens`，保证状态栏和自动压缩用的是同一个数字 |
| 同上 | `summarize` | 从工具参数里取 `path`、`command`、`pattern`、`name` 或 `query`，最多 60 个字符，用来标明“这是哪次调用的结果” |
| 同上 | `emit_context_usage` | 发出 `ProgressEvent::ContextUsage`。子代理（`depth > 0`）不发，否则状态栏会在主、子代理的数字之间跳动 |
| 同上 | `CacheStats::record` | 累计缓存命中，见 [cache-hit-rate](../../cache-hit-rate/04-engineering/technical-design.md) |
| `agent.rs` | `model_loop` | 每次模型返回和每次压缩之后各发一次 |
| `control.rs` | `RuntimeHandle::context_usage` | 空闲时直接计算；`/context` 走这里 |
| `crates/mako-tui/src/commands.rs` | `context_text` | 把 `ContextUsage` 排成 `/context` 的文字 |

数据从产生到显示只有两条路：

```text
运行中：模型返回 → record_usage → context_usage() → 事件 → 快照 context → 状态栏
/context：RuntimeHandle::context_usage() → try_lock(agent)
           成功（空闲）→ 直接计算
           失败（运行中）→ 返回快照里最近一次的数字
```

用 `try_lock` 而不是 `lock`，是因为任务运行时 `Agent` 一直被占用，等锁会让界面卡到任务结束。

**为什么总数和分项之和对不上？** 总数以厂商报告的真实值为基准，分项只能按字节估算。没有强行按比例缩放分项，是因为那会让一个估算值看起来像精确值。`/context` 的标题里注明了“估算”。

## 8. 测试

测试名就是需求清单，可以对照源码阅读：

| 测试 | 覆盖 |
|---|---|
| `breakdown_matches_the_conversation` | 分项与消息角色一致；最大结果按大小排序 |
| `provider_reported_tokens_take_precedence` | 有厂商数据时优先使用 |
| `runtime_events_and_snapshot_track_usage` | 事件和快照同步更新 |
| `cache_hits_accumulate_and_reset_with_the_conversation` | 缓存统计随会话累计和清零 |
| `model_switch_drops_old_prompt_baseline_but_keeps_session_cache_totals` | 切换模型后丢弃旧基线 |

**覆盖要点**

- 统计：分项与消息角色对应正确；最大工具结果按大小排序，最多 5 条，摘要包含路径或命令；估算值与压缩判断使用的数字一致；厂商报告了 `prompt_tokens` 时优先使用。
- 事件：一次运行中每个模型返回后都有 `context_usage` 事件，快照的 `context` 随之更新。
- 空闲：`RuntimeHandle::context_usage()` 能返回结果；新会话后数字回落。
- 协议：`context` 命令可用。
- TUI：状态栏显示百分比；`/context` 弹窗显示明细（PTY 验收）。
