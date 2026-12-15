# “模型响应超过 16 MiB”：一个量错了东西的上限，和一个被思考吃掉的摘要

> 对应修复：[PR #39](https://github.com/BiuBiuHu/mako/pull/39)（2026-12-14）
> 技术方案：[model-output-limits](../model-output-limits/04-engineering/technical-design.md)
> 关键词：SSE 外壳、字节上限、`max_tokens`、思考 token、`finish_reason: length`、有类型的错误

## 1. 现象

用 `deepseek-flash`（默认开思考，官方最大输出 384K token）时遇到两个错误：

1. 让模型一次写完整个游戏时：`错误：模型响应超过 16 MiB`。
2. 对话太长触发上下文压缩时：`上下文压缩：生成摘要失败，会话保持不变: 模型未正常完成（length）…`

第一个错误很反直觉：一个 HTML 游戏文件，怎么会有 16 MiB？

## 2. 问题一：16 MiB 量的到底是什么

### 2.1 原代码

`crates/mako-sdk/src/provider/streaming.rs` 的读循环：

```rust
count += chunk.len();
ensure!(count <= 16 * 1024 * 1024, "模型响应超过 16 MiB");
```

`chunk` 是**网络上收到的原始字节**。

### 2.2 流式响应里一个 token 有多大

流式响应里每个 token 都包在一个完整的 JSON 外壳里。DeepSeek 的一块长这样：

```
data: {"id":"0c6a…","object":"chat.completion.chunk","created":1765720000,"model":"deepseek-flash","system_fingerprint":"fp_…","choices":[{"index":0,"delta":{"content":"x"},"logprobs":null,"finish_reason":null}]}
```

用和 DeepSeek 同格式的块实测：

| 块类型 | 一块的字节数 | 有效内容 |
|---|---|---|
| 正文 `content` | 294 | 1 个 token，约 1～4 字节 |
| 思考 `reasoning_content` | 326 | 同上 |
| 工具参数 `tool_calls[].function.arguments` | 343 | 同上 |

原始字节是有效内容的 **50～100 倍**。16 MiB 原始字节大约只够 5～6 万个 token。而 DeepSeek 开思考时默认输出上限正好是 64K token（思考也算在内）。写一个大文件时，思考 + 工具参数很容易超过 5 万 token，于是模型还没写完就被 Mako 自己掐断了，而真正写出的代码可能只有一两百 KB。

### 2.3 根因

这个上限想保护的是**内存**，但它量的是**网络流量**。外壳在解析完之后就丢掉了，从来不占内存。上限的含义和它测量的东西对不上。

> 经验一：给一个上限之前，先写清楚“它在保护什么”，再确认测量的正是那个东西。

### 2.4 方案：按留在内存里的内容计数

```
模型服务 ──SSE 字节──▶ 读循环
                         │ wire += chunk.len()     ≤ 256 MiB（只防失控）
                         │ pending + event         ≤ 16 MiB（单个事件缓冲）
                         ▼
                      Accumulator::event
                         │ kept += 正文/思考/工具参数/其他扩展字段
                         │                         ≤ 16 MiB（真正的内存上限）
                         ▼
                      Accumulator::complete
```

累加器每追加一段内容就调用：

```rust
fn keep(&mut self, bytes: usize) -> Result<()> {
    self.kept += bytes;
    ensure!(self.kept <= MAX_RESPONSE_BYTES, response_too_large());
    Ok(())
}
```

原始字节仍保留一个 256 MiB 的宽上限，只用来防一个永不结束的流（比如服务端故障时不停发空块）。DeepSeek 384K token 全部输出时原始字节约 100～130 MiB，碰不到它。另外单个未结束事件也限制在 16 MiB，防止服务端发一行永远不换行的数据。

对比过的方案：

| 方案 | 问题 |
|---|---|
| 原始字节上限调到 128 MiB | 外壳大小随厂商变化（带 `usage:null`、`logprobs` 的更大），总要猜倍数，而且这个数本身没有意义 |
| 按模型最大输出 token 推算 | 要维护每个模型的最大输出表，自定义网关不知道值 |
| **按实际保留的内容计数（选用）** | 含义清楚：384K token 的 UTF-8 最多约 2 MB，工具参数的 JSON 转义最多再翻一倍，16 MiB 足够 |

顺带一提，同一天的 [PR #36](02-prompt-cache-hit-rate.md) 让流式请求带上 `stream_options.include_usage`，DeepSeek 每块都会多一个 `"usage":null`，外壳更大。这也说明按原始字节计数站不住。

### 2.5 修完一个上限，下一个上限就露出来了

只修字节上限还不够：DeepSeek 开思考时默认 `max_tokens` 是 64K，思考也算在内。修完之后，同样的长回复会改为在 64K token 处以 `length` 结束。

所以内置 `deepseek` 默认发送 `max_tokens = 131072`。为什么不直接用官方上限 393216：

- 131072 是 DeepSeek 自己在 `reasoning_effort: "max"` 时的默认值，是厂商认为合理的长回答额度；
- 单次输出 384K token 需要很长时间，中途网络断开就全部白费，这种规模更适合分文件写；
- 只按实际生成的 token 计费，调高上限本身不增加费用。

用户写 `extra_body.max_tokens` 可以覆盖。

> 经验二：一条请求链上往往有好几道上限。拆掉最紧的那道，下一道就会成为新的瓶颈。修的时候把整条链上的上限都列出来。

## 3. 问题二：摘要被思考吃掉了

### 3.1 原因

对话太长时，Mako 让当前模型写一段摘要来替换旧历史。摘要请求原来和普通请求用完全一样的请求体：

- 思考照常开着。要总结的历史越长，模型想得越久；思考 token 计入 `max_tokens`，摘要还没写完额度就用光了，`finish_reason` 是 `length`。
- `parse_completion` 把 `length` 当成普通错误，压缩直接失败，没有任何补救。

### 3.2 方案一：摘要请求关思考，并有自己的输出上限

新增单次请求的调整项：

```rust
RequestOptions { disable_thinking: bool, max_output_tokens: Option<u32> }
ModelProvider::complete_with_options(...)  // 带默认实现，测试里的假 provider 不用改
```

摘要请求带 `disable_thinking: true` 和 32,768 的输出上限（正常摘要只有几千 token，余量留给关不掉思考的模型）。选项在合并 `extra_body` **之后**应用，所以能覆盖配置里开思考的参数。

难点是**每家关思考的方式都不一样**，`ProviderConfig::disable_thinking()` 按官方文档分别处理：

| 厂商 | 做法 |
|---|---|
| 通义千问 | `enable_thinking: false`，删掉 `thinking_budget` 等相关字段 |
| DeepSeek | `thinking: {"type":"disabled"}`，删掉 `reasoning_effort` |
| Kimi K3 / MiniMax-M4 | **不能关思考**，传 `thinking` 会报错；改为 `reasoning_effort: "low"` |
| 智谱 GLM | 不改。默认模型 GLM-5.4（以及 5.3、5.3-flash）官方说明不能关思考 |
| 自定义网关 | 只有配置里显式写了 `thinking.type == "enabled"` 才翻成 `disabled` |

`set_max_output_tokens()` 也有个小讲究：配置里已经用 `max_completion_tokens`（Qwen、MiniMax 推荐的新字段）就改它，否则写 `max_tokens`，避免同一请求里出现两个矛盾的上限字段。

为什么关思考，而不是只把上限调大：摘要是“按清单复述已知事实”，不需要推理；只调大上限，费用和等待时间随思考增长，对不能关思考的模型上限再大也可能被耗尽。所以两者都做。

### 3.3 方案二：被截断时少压缩一些，再试一次

```
Agent::summarize(messages, cut)
  第 1 次：关思考 + 32768
    ├─ Ok(摘要) → 完成
    └─ Err(OutputTruncated) → retry_cut()：在 messages[1..cut] 里按字节取约一半处的合法切点
  第 2 次：同样的选项 + 提示“上次被截断，这次覆盖更少历史，控制在约 2000 词内”
    ├─ Ok(摘要) → 完成；后一半消息原样留在尾部
    └─ Err → “缩小范围重试后摘要仍未完成，会话保持不变”
```

`retry_cut()` 不能切在 `tool` 消息上，否则工具调用和它的结果会被拆开，会话就不合法了。只有一轮可摘要时返回 `None`，不重试。

| 方案 | 结果 |
|---|---|
| 同样的范围，丢掉中间旧消息再总结 | 被丢的消息从摘要里彻底消失 |
| **只总结前一半，后一半原样保留（选用）** | 不丢信息。代价是这次释放的空间少一些；仍超阈值的话，下一轮会再压缩（每个任务最多自动压缩 3 次，已有机制） |

只重试一次：第二次还失败，说明问题不在长度，再试只会浪费时间和费用。

### 3.4 为什么 `length` 要变成有类型的错误

压缩需要区分“被截断”和“其他失败”（网络错误、空摘要）。如果靠比较错误字符串，任何措辞修改都会让重试悄悄失效。现在：

```rust
Err(error) if !retry && error.downcast_ref::<OutputTruncated>().is_some() => { /* 缩小范围重试 */ }
```

`OutputTruncated` 的显示文字保留原来的“模型未正常完成（length…）”，所以原有界面提示和测试不受影响。以后主循环也可以基于它做“输出被截断时自动续写”。

> 经验三：调用方需要据此做决策的错误，就给它一个类型。字符串匹配是一颗定时炸弹。

## 4. 验证

单测和集成测试 8 个，包括：20 MiB 的 DeepSeek 格式外壳不再报错而内容超过 16 MiB 仍报错；流式和非流式的 `length` 都是 `OutputTruncated`；各厂商关思考的方式；摘要截断重试一次且后一半原样保留；两次都截断时会话不变；无法再切分时不重试。

PTY 验收 `scripts/acceptance_long_output.py`：本地服务按 DeepSeek 真实格式发送，真实 `mako tui` 跑三个场景，并用 `--expect-bug` 对旧二进制复现：

| 场景 | 修复前 | 修复后 |
|---|---|---|
| 一次回复思考后写约 280 KB 的 game.html | `错误：模型响应超过 16 MiB`，文件没写出 | 26.5 MiB 的 SSE 只携带 283 KB 内容，文件逐字节一致 |
| `/compact`，开思考时服务端返回 `length` | 压缩失败，和用户看到的原文一致 | 摘要请求带 `thinking: disabled` 和 `max_tokens: 32768`，成功 |
| `/compact`，第一次摘要必定 `length` | 不重试，失败 | 第一次覆盖 6097 字被截断，重试覆盖 4064 字成功 |

还没有用真实 DeepSeek Key 跑过。

## 5. 留下的限制

- **主对话的 `length` 仍然直接结束本轮**。被截断的回复可能带着不完整的工具参数，不能执行；自动续写需要单独设计。
- GLM 当前默认模型无法关思考，摘要只能依靠 32K 上限和重试。
- 自定义网关只有显式开了思考才会被关掉，Mako 不猜测第三方的参数格式。

## 6. 可以带走的经验

1. 上限要量它想保护的东西。流式协议里，网络字节和内存占用可以差两个数量级。
2. 拆掉一道上限，顺着链路检查下一道。
3. 思考模型的 `max_tokens` 包含思考。不需要推理的辅助请求（摘要、分类）应该关思考。
4. 关思考没有统一参数，要按厂商文档逐家处理，并接受“有些关不掉”。
5. 失败重试时缩小问题规模，并保证失败时状态不变。
6. 需要分支处理的错误用类型表达，而不是字符串。

## 延伸：今晚这几个问题之间的联系

[01](01-model-context-window.md) 把上下文预算提到 1M 之后，摘要要处理的历史会更长，更需要本文的关思考和截断重试；[02](02-prompt-cache-hit-rate.md) 打开 `include_usage` 之后，流式外壳更大，再次说明不能按原始字节计数。三个修复是同一个主题的三个侧面：**本地对模型的假设（窗口、输出、协议格式）要跟上模型本身**。
