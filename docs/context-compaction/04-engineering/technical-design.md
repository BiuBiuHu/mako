# 上下文自动压缩：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-11 | 初版：按 token 估算触发、两阶段压缩、`/compact`、归档与事件 |
| v1.0 | 2026-12-24 | 补充关键代码路径与测试对照；更正默认预算和已完成的后续项 |

## 1. 结论

当估算的上下文达到 `max_context_tokens` 的 80% 时，Runtime 在下一次调用模型前自动压缩会话。压缩分两步：先把旧的大块工具输出替换成短摘要；仍然超限时，再请当前模型把较早的对话总结成一段摘要，替换掉原始消息，只保留最近的一段原文。压缩前的完整会话会归档到会话文件旁边。用户也可以用 `/compact [重点]` 手动触发。

## 2. 背景与问题

- 现在每次调用模型前都会检查序列化后的字节数，超过 `max_context_bytes`（默认 2,000,000 字节）就直接报错，任务中断。长任务（大量读文件、跑测试）迟早会撞上这条线。
- 这个字节预算和模型真正的限制对不上。模型限制的是 token，默认 2 MB 对 128K token 的模型来说太大，往往厂商接口先报错，本地检查根本没起作用。
- 结果就是：长任务要么被本地预算打断，要么被厂商以“上下文过长”拒绝。两种情况用户都只能新开会话，之前的进度全部丢失。

这是 Mako 和 Claude Code 之间最大的差距，Claude Code 会在接近上下文窗口时自动压缩。

## 3. 目标与非目标

**目标**

1. 长任务不会因为上下文变长而中断，最多 100 轮以上的工具调用也能继续。
2. 压缩后模型仍然知道：用户要什么、做过哪些决定、改过哪些文件、现在进行到哪一步。
3. 压缩可观察：TUI 和 JSONL 宿主能看到一次压缩前后的大小。
4. 不丢数据：压缩前的完整记录保存在磁盘上。
5. 不破坏现有约束：会话校验（工具调用与结果配对）、取消、审批、会话恢复都照常工作。

**非目标（本轮不做）**

- 精确的 tokenizer：各家国产模型的分词器不同，也不公开，本地不做精确计数。
- 跨会话的长期记忆：那是 P3 的“自动记忆”。
- 让用户编辑或浏览归档：归档文件先保存下来，浏览界面以后再做。

## 4. 关键决策与理由

### 4.1 用 token 估算触发，而不是继续用字节

| 方案 | 优点 | 缺点 |
|---|---|---|
| A. 保留字节预算 | 不用改 | 和模型限制对不上，正是问题来源 |
| B. 本地引入 tokenizer（如 tiktoken） | 精确 | 国产模型分词器不同，引入依赖仍然不准 |
| **C. 以厂商返回的 `usage.prompt_tokens` 为准，加上新消息的估算（选用）** | 以真实值为主，不需要新依赖 | 第一次调用前只能估算 |

选 C。OpenAI 兼容接口每次都会返回 `usage.prompt_tokens`，这是厂商自己算的真实值。在它的基础上，只需要估算上次调用之后新加入的消息（通常是几条工具结果）。

估算公式取 **字节数 ÷ 3**。中文在 UTF-8 中每个字 3 字节，大约对应 1 个 token，所以估得很准；英文和代码大约 4 字节一个 token，按 3 来算会多估约 33%。这样的误差只会让压缩提前一点，不会让请求超限，方向是安全的。

`max_context_tokens` 默认 128,000。这是目前主流国产模型都能支持的下限；模型窗口更大的用户可以在配置里调高。（2026-12-14 起预算改为跟随当前模型的官方窗口，128,000 只作为未知模型的兜底，见 [model-context-window](../../model-context-window/04-engineering/technical-design.md)。）原有的 `max_context_bytes` 保留，作为最后一道硬上限，防止估算失效时把超大请求发出去。

### 4.2 为什么阈值是 80%

需要给三样东西留出空间：模型的回答（Qwen 默认 `max_completion_tokens` 为 32,768，约占 128K 的 25%）、压缩期间新增的工具结果，以及估算误差。另外，摘要调用本身也要把旧对话发给模型，阈值太高时这次调用可能会超限。80% 是 Claude Code 等同类工具普遍采用的水平。

### 4.3 两阶段压缩：先裁剪工具输出，再做模型摘要

| 方案 | 优点 | 缺点 |
|---|---|---|
| A. 只丢弃最旧的消息 | 简单、无额外调用 | 丢掉用户最初的需求和关键决定，模型会“失忆” |
| B. 每次都让模型总结 | 信息保留最好 | 每次压缩多一次调用，有成本和延迟，且摘要本身可能出错 |
| **C. 先裁剪旧工具输出，不够再总结（选用）** | 大部分情况零额外调用；必要时保留语义 | 实现稍复杂 |

coding agent 的上下文主要被工具输出占满（读文件、测试日志），这些内容一旦用过，后续很少需要原文。所以第一步只把较早的大块工具结果（超过 1,000 字节，且不在最近 8 条之内）替换成 `{"pruned":true,"original_bytes":N,"head":"前 400 字"}`。这一步不调用模型，确定性强，通常就能腾出一大半空间。

只有裁剪后仍然超过阈值，或用户手动执行 `/compact` 时，才进入第二步，用模型做摘要。

### 4.4 摘要的切分点：只能在“工具调用完整”的位置切

会话校验要求每个带 `tool_calls` 的 assistant 消息后面紧跟全部对应的 tool 结果。因此切分点只能选在非 tool 消息上：从末尾往前累加，直到保留的“尾部”达到预算的 30%，然后选这个位置上的非 tool 消息作为切点。切点之前的消息（不含 system）交给模型总结，切点及之后的消息原样保留。

保留尾部原文的理由是：最近几轮的精确内容（刚读的代码、刚失败的测试）对下一步最重要，摘要会丢失细节。

### 4.5 摘要放在哪里

摘要作为一条 `user` 消息，放在 system 之后，开头注明“以下是此前对话的自动摘要”。不放进 system，原因有两个：system 每轮都会根据项目指令重建（`refresh_system`），放进去会被覆盖；并且会话校验只允许有一条 system 消息。如果保留的尾部恰好以 user 消息开头，就把摘要合并进这条消息，避免连续出现两条 user 消息，因为部分厂商不接受这种情况。

### 4.6 用当前模型生成摘要

不单独配置“摘要模型”，以免多出一套凭证和配置。摘要请求不带工具定义，用专门的系统提示，要求保留：用户的原始需求和约束、已做的决定、修改和读取过的文件路径、遇到的错误、当前进度和待办。用户在 `/compact` 后面写的重点会追加到这段提示里。

摘要请求会关闭思考（不能关的模型降到最低档），并自带 32,768 token 的输出上限；如果仍因 `length` 被截断，会只总结前一半历史再试一次。原因见 [model-output-limits](../../model-output-limits/04-engineering/technical-design.md)。

### 4.7 归档而不是覆盖

压缩会改写会话文件，因此改写前先把完整会话保存为 `<会话文件>.compact-N.json`。这样做的理由是：会话恢复依赖这份文件，而摘要可能出错；保留原文后，用户可以排查问题，以后实现的检查点和回退（P2）也可以利用这些归档。

### 4.8 防止反复压缩

如果单个工具结果或尾部本身就非常大，压缩后可能马上又超限，导致每一轮都在压缩。因此每次任务最多自动压缩 3 次；超过后，仍按原逻辑在达到硬上限时报错，并提示用户执行 `/compact` 或新开会话。这与 Claude Code 遇到“压缩抖动”时停止并报错的做法一致。

## 5. 详细设计

### 5.1 配置

`Config` 新增字段 `max_context_tokens`，取值不能小于 4,096。不写时跟随当前模型的窗口，窗口未知时按 128,000（`Agent::context_budget`）。已有配置文件不需要修改。

### 5.2 Runtime 流程

在每轮调用模型之前：

1. `estimate = last_prompt_tokens + bytes(上次调用后新增的消息) / 3`；如果还没有调用过模型，就用 `bytes(全部消息与工具定义) / 3`。
2. 当 `estimate >= 0.8 × max_context_tokens`，且本任务的自动压缩次数少于 3 次时，执行压缩。
3. 保留原有的字节硬上限检查。

压缩步骤：

1. 归档当前会话（仅在指定了会话文件时）。
2. 第一步：裁剪旧工具输出。
3. 如果是手动触发，或估算值仍然高于阈值，执行第二步：选切点、请求模型生成摘要、替换消息。
4. 校验新会话（`Session::validate`），保存检查点。
5. 发出 `ProgressEvent::ContextCompacted` 事件，包含 `before_tokens`、`after_tokens`、`pruned_tool_results`、`summarized_messages`、`manual`。
6. 清空 `last_prompt_tokens`，因为压缩后旧的真实值不再适用。

压缩期间可以取消。取消时会话保持压缩前的状态，因为替换消息发生在摘要成功返回之后。

### 5.3 `/compact [重点]`

- TUI 把它加入本地命令列表，通过 `runtime.submit` 提交，复用现有的任务生命周期（取消、事件、忙碌状态）。
- `Agent` 识别以 `/compact` 开头的输入：不追加 user 消息，直接执行一次手动压缩（一定进入第二步），并返回“已压缩：X → Y token”作为本次结果。
- `chat` 子命令同样支持。

### 5.4 协议

JSONL 新增 progress 事件 `{"type":"context_compacted", ...}`。这是新增的事件类型，按协议约定宿主应忽略不认识的事件，所以 `protocol_version` 保持为 1。

## 6. 风险与应对

| 风险 | 应对 |
|---|---|
| 摘要遗漏关键信息 | 保留最近 30% 原文；摘要提示列出必须保留的内容；完整原文已归档 |
| 摘要调用本身超限 | 发给摘要模型的旧对话会逐条截断（每条最多 2,000 字），总长度控制在 `max_context_tokens` 的一半以内 |
| 估算偏低导致厂商报错 | 以真实的 `prompt_tokens` 为主；英文偏高估；保留字节硬上限 |
| Qwen 推理密文必须原样回传 | 只删除被摘要掉的消息，保留的尾部消息不动，其中的 `extra` 字段原样保留 |
| 子代理 | 子代理有独立会话，同样适用这套逻辑，不需要额外处理 |

## 7. 关键代码路径

代码集中在 `crates/mako-runtime/src/agent/compaction.rs`，触发点在 `agent.rs` 的 `model_loop`。

### 7.1 常量

| 常量 | 值 | 含义 |
|---|---|---|
| `COMPACT_RATIO` | 0.8 | 用量达到预算的多少时触发 |
| `MAX_AUTO_COMPACTIONS` | 3 | 单次任务最多自动压缩几次 |
| `KEEP_RECENT_TOOL_RESULTS` | 8 | 裁剪时保留最近几条工具结果 |
| `PRUNE_MIN_BYTES` | 1000 | 小于这个字节数的结果不裁剪，裁了也省不下多少 |
| `PRUNE_HEAD_CHARS` | 400 | 被裁剪的结果保留开头多少字符 |
| `TAIL_RATIO` | 0.3 | 摘要后保留多大比例的最近原文 |
| `SUMMARY_MAX_OUTPUT_TOKENS` | 32768 | 摘要请求的输出上限 |

### 7.2 用量怎么算：`estimated_tokens`

```text
有厂商报告：上次的 prompt_tokens + 之后新增消息的估算
没有报告：  全部消息和工具定义的估算
估算规则：  estimate_tokens(bytes) = ceil(bytes / 3)，每张图片另加 1500
```

`record_usage` 在每次模型返回后记下 `(prompt_tokens, 当时的消息条数)`，下次只需要估算新增的部分，误差不会累积。切换模型时这个基线会清空，因为不同模型的分词方式不同。

### 7.3 一次压缩的调用顺序

```mermaid
sequenceDiagram
  participant L as model_loop
  participant C as compact()
  participant P as ModelProvider
  participant F as 会话文件
  L->>L: estimated_tokens >= compact_threshold ?
  L->>C: compact(manual = false)
  C->>C: PreCompact hooks（只通知）
  C->>C: 克隆 session，在副本上操作
  C->>C: prune_tool_results()
  alt 手动触发，或裁剪后仍超过阈值
    C->>C: cut_point() 选切点
    C->>P: summarize()：不带工具、关闭思考
    P-->>C: 摘要
    opt 输出被截断（OutputTruncated）
      C->>P: retry_cut() 缩小范围，只重试一次
    end
    C->>C: 摘要 + 尾部原文
  end
  C->>C: validate()
  C->>F: 原会话归档为 .compact-N.json
  C->>F: 新会话替换 self.session 并 checkpoint
  C-->>L: ContextCompacted 事件
```

**在副本上操作**是这段代码最重要的性质：摘要失败、校验失败、用户取消时直接返回错误，`self.session` 从未被改动，用户不会丢失对话。

### 7.4 关键函数

| 函数 | 做什么 | 要点 |
|---|---|---|
| `prune_tool_results` | 从后往前数，跳过最近 8 条工具结果，其余大结果只留开头 | 消息条数和 `tool_call_id` 不变，所以对话仍然合法 |
| `cut_point` | 从末尾累计字节，让保留的尾部约占**预算**的 30% | 切点不能落在 `tool` 消息上，否则工具结果会失去对应的调用 |
| `render_transcript` | 把要总结的消息转成纯文本，每条最多 2000 字符 | 总长限制在预算的一半，超出时丢弃中间部分，但**保留第一条用户消息**，那是任务的由来 |
| `summarize` | 发一次独立请求 | 不带工具，避免模型去干活；关闭思考，避免思考占满输出 |
| `retry_cut` | 摘要被截断时只总结较早的一半 | 只有一轮对话、无处可切时不重试 |
| `archive_path` | 找到第一个未占用的 `.compact-N.json` | 不覆盖已有归档 |
| `manual_compact` | `/compact [重点]` 的入口 | 不看阈值，直接进入摘要这一步，重点拼进摘要要求里。对话太短、没有可切的位置时不改动 |

摘要并入尾部的第一条用户消息；如果尾部不是以用户消息开头，就单独作为一条用户消息插入。

## 8. 测试

测试名就是需求清单，可以对照源码阅读：

| 测试 | 覆盖 |
|---|---|
| `pruning_old_tool_output_is_enough_and_needs_no_summary_call` | 只裁剪就够时，不发摘要请求 |
| `manual_compact_summarizes_with_focus_and_archives_the_original` | `/compact 重点`：重点进入请求，原对话有归档 |
| `automatic_compaction_stops_after_three_attempts` | 第 4 次不再压缩，避免反复花钱 |
| `short_conversation_is_left_untouched_by_manual_compact` | 对话太短时不改动 |
| `summary_request_turns_thinking_off_and_sets_its_own_output_limit` | 摘要请求关闭思考，单独设置输出上限 |
| `truncated_summary_is_retried_once_over_less_history` | 被截断后缩小范围重试一次 |
| `summary_truncated_twice_leaves_the_session_unchanged` | 两次都失败时会话不变 |
| `single_turn_summary_that_is_truncated_is_not_retried` | 无处可切时不重试 |
| `cut_point_never_splits_tool_results` | 单元测试：切点不拆开调用和结果 |
| `prune_keeps_recent_and_small_results` | 单元测试：最近的和小的结果不裁剪 |
| `transcript_drops_oldest_middle_but_keeps_first_request` | 单元测试：转录稿保留第一条请求 |

**覆盖要点**

- 单元/集成测试（本地模拟模型）：
  - 超过阈值后自动裁剪旧工具输出，任务继续完成，并且不调用摘要。
  - 裁剪后仍然超限时触发摘要；摘要请求不带工具定义；新会话以摘要开头，并通过校验。
  - 切点不会拆开工具调用和它的结果。
  - 指定会话文件时生成 `.compact-1.json` 归档。
  - `/compact 重点` 一定会调用摘要，并且重点出现在摘要请求里。
  - 本任务第 4 次需要压缩时不再压缩，达到硬上限后报错。
  - 配置中 `max_context_tokens` 的默认值和校验。
- 回归：`cargo test --workspace` 全部通过。

## 9. 后续

- ~~在 TUI 状态栏显示上下文占用~~：已实现，见 [context-usage](../../context-usage/04-engineering/technical-design.md)。
- 项目指令里的“压缩说明”段落自动并入摘要提示。
- P2 的检查点功能复用 `.compact-N.json` 归档。
