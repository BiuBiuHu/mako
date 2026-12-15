# 断流恢复与长思考显示

| 版本 | 日期 | 说明 |
|---|---|---|
| v1.0 | 2026-12-15 | 初版：修复 [2026-12-15 macOS 试用问题](../../triage/2026-12-15-macos-preview/README.md) M-01～M-04 |

## 1. 一句话结论

模型连接在回复**完整之前**断开时，SDK 把它报告成一个有类型的错误 `StreamInterrupted`，Agent 主循环用**同一份对话**自动重发（最多 2 次，间隔 1 秒、3 秒），并发出 `model_retry` 事件让界面把半截内容标为作废；因为半截回复从未写入会话、其中的工具调用从未执行，所以重发不可能重复任何操作。重试用完仍失败时，`/retry` 会按任务类型恢复：普通任务从当前状态继续，目标模式恢复目标。界面上，思考区改为“先按终端宽度折行，再取尾部 6 个可见行”，高度不再跳；思考超过 64k 字后保留**最近**的 64k 字并在标题标明“思考预览已达上限”；模型超过 15 秒没有新数据时，状态行显示“N 秒未收到模型数据”。

| 编号 | 问题 | 根因 | 修复 |
|---|---|---|---|
| M-01 | 长响应中途断开，任务停住 | 读响应体出错直接让整次运行失败；目标模式下 `/retry` 只跑一步普通任务，提示又同时给出 `/retry` 和 `/goal resume` | 自动重试 + `StreamInterrupted` 类型 + `/retry` 恢复已暂停的目标 + 提示合并 |
| M-02 | 思考区抖动 | 先取尾部 6 条**原始行**再折行，长行进出时可见高度在 6～很多行之间跳；向上翻阅时滚动锚点只处理“变长” | 先折行再取尾部；锚点同时处理变长和变短 |
| M-03 | 64.0k 字后像卡死 | 达到上限后直接丢弃新思考，画面冻结；计时器一直走，看不出是否还在收数据 | 滚动保留最近 64k 字并标明；状态行显示静默时长 |
| M-04 | 100 轮保护暂停 | 不是 bug：提示已与断流区分，恢复不重复操作 | 保留逻辑；补充测试说明 |

## 2. 要解决的问题

### 2.1 现场

截图里的错误是：

```text
读取模型流失败: error decoding response body: request or response body error:
error reading a body from connection: Software caused connection abort (os error 53)
```

`os error 53` 是 macOS 的 `ECONNABORTED`：本机内核认为这条 TCP 连接被“软件”中止了，常见原因是代理/VPN 切换、Wi-Fi 切换、休眠唤醒、中间设备回收连接。它发生在**已经收到 HTTP 200 并开始读 SSE 之后**。这时 provider 已经把约 37.8k 字的思考推给了界面。

我们无法从客户端判断到底是模型服务、代理还是本机网络断的（triage 文档也这么说）。但不论原因，客户端能做的事是一样的：**这一轮回复不可信，作废，再要一次**。

### 2.2 为什么以前不重试

旧设计（见 [model-provider §6](../../model-provider/04-engineering/technical-design.md)）只在“还没开始读流”时重试 429/5xx，理由是“部分内容可能已经推给了界面”。这个担心是对的，但结论过于保守：

- 推给界面的只是**显示**，不是状态。会话里没有这条半截消息，工具也没执行。
- 真正的风险是“界面上看着像两份回复叠在一起”。这可以由一个事件解决：告诉界面“刚才那段作废了”。

所以把重试从 provider 挪到 Agent 主循环，并加一个事件，就能既安全又友好。

### 2.3 难点

1. **哪些错误可以重试？** 只能重试“连接层”的失败。HTTP 400（参数错误）、401（Key 错误）、`finish_reason = length`（输出上限）重试多少次都一样，必须立即失败。
2. **重试一定不能重复副作用。** 一轮回复里可能已经流出了半个 `write_file` 调用。
3. **用户要能区分“自动重试中”“彻底失败”“轮数上限暂停”。**
4. **目标模式**有自己的轮数、预算和状态机，`/retry` 不能绕过它。

## 3. 架构与数据流

### 3.1 分层职责

```
mako-sdk  (provider.rs / provider/streaming.rs)
  └─ 判断“这是连接中断”：返回 StreamInterrupted（类型），其余错误照旧
mako-runtime (agent.rs::complete_with_retry)
  └─ 决定“要不要重发、等多久、何时放弃”；发出 ProgressEvent::ModelRetry
mako-runtime (control.rs::continue_run)
  └─ /retry、空输入 Enter：目标已暂停 → resume_goal；否则普通 continue
mako-tui (lib.rs / conversation.rs)
  └─ 展示：作废半截内容、重试提示、思考区折行与上限、静默时长
```

为什么判断在 SDK、决策在 Runtime：SDK 最清楚错误从哪来（`send()` 还是 `chunk()`），但不知道上层的语义（会话、取消、目标）；Runtime 知道这些，但不该去解析 reqwest 的错误字符串。用一个类型做接口，两层各管各的。

### 3.2 时序：一次断流与自动重试

```
TUI            Runtime(model_loop)          SDK(complete_stream)          模型服务
 |                    |                              |                         |
 |                    |-- complete_streaming() ----->|-- POST stream=true ---->|
 |<-- reasoning_delta-|<----- Reasoning("…") --------|<----- data: {...} ------|
 |   (思考区实时显示)  |                              |        ……                |
 |                    |                              |<----X 连接被中止 ---------|
 |                    |<-- Err(StreamInterrupted) ---|                         |
 |<-- model_retry ----|  (会话未变，工具未执行)        |                         |
 | 折叠半截思考、       |-- sleep 1s（可被取消）        |                         |
 | 显示“第 1/2 次”     |-- complete_streaming() ----->|-- POST（同一份对话）---->|
 |<-- reasoning_delta-|<-----------------------------|<----- 新的回复 ----------|
 |<-- completed ------|                              |                         |
```

### 3.3 /retry 的路由

```
/retry 或 空输入 Enter
   │
   ▼
RuntimeHandle::continue_run()
   ├─ snapshot.goal.status == Paused ─► resume_goal(默认预算) ─► Job::Goal { fresh: false }
   └─ 否则 ────────────────────────────► Job::Continue（从最后的 user/tool 消息继续）
```

## 4. 关键代码路径

### 4.1 SDK：把连接中断变成类型

`crates/mako-sdk/src/provider.rs`

- `pub struct StreamInterrupted { pub message: String }`：实现 `Display` + `Error`，`message` 已经脱敏。和 `OutputTruncated` 一样是“可以被 `downcast_ref` 识别的错误”。
- `fn error_chain(&dyn Error) -> String`：把 reqwest 的错误链拼成 `外层: 内层: 最内层`，所以截图里那一长串 `error decoding response body: … (os error 53)` 原样保留，便于排查。
- `OpenAiCompatible::send_error(e, prefix)`：`send()` 失败时调用。`e.is_builder()`（请求本身构造不出来）不可重试，返回普通错误；其余（拒绝连接、超时、TLS、连接重置）返回 `StreamInterrupted`。
- `OpenAiCompatible::body_error(e, prefix)`：`response.chunk()` 失败时调用，一律是 `StreamInterrupted`。
- `OpenAiCompatible::new`：reqwest 客户端新增 `tcp_keepalive(30s)` 和 `pool_idle_timeout(30s)`。前者让长连接定期发 TCP 保活包，减少 NAT/代理把它当空闲连接回收；后者避免复用一个对端已经关掉的旧连接。这两项是**降低概率**，不是修复，真正兜底的是重试。

`crates/mako-sdk/src/provider/streaming.rs`

- `complete_stream` 里 `send()` 和 `chunk()` 的错误改走 `send_error` / `body_error`，前缀保持 `模型连接失败：` / `读取模型流失败: `，用户看到的文字不变。
- `Accumulator::complete`：流**干净地**结束（服务器正常关闭），但既没有 `[DONE]` 也没有 `finish_reason`，说明回复被截在半路，同样返回 `StreamInterrupted("模型流在 [DONE] 前中断…")`。如果已经有 `finish_reason` 但缺 `[DONE]`，仍按旧逻辑报普通错误（回复其实完整了，属于协议不规范，不是网络问题）。

### 4.2 Runtime：重试循环

`crates/mako-runtime/src/agent.rs`

- `pub(crate) const STREAM_RETRY_DELAYS: [u64; 2] = [1, 3];`：两次重试，分别等 1 秒和 3 秒。
- `Agent::complete_with_retry(definitions, cancellation, emit, delta)`：`model_loop` 原来直接调 `provider.complete_streaming`，现在调它。逻辑：
  1. `tokio::select!` 同时等取消和模型回复（取消优先，`biased`）。
  2. 成功直接返回；错误不是 `StreamInterrupted` 直接返回（不重试）。
  3. 重试次数用完：给错误加上下文 `模型连接连续中断 3 次，已自动重试 2 次仍失败`，返回。
  4. 否则发 `ProgressEvent::ModelRetry { attempt, max_attempts, delay_secs, error }`，等待（等待也能被 Esc/Ctrl+C 立即取消），回到第 1 步。**重发的是 `self.session.messages`，和上次完全一样**，因为失败的那次回复根本没 push 进会话。
- 为什么安全：看 `model_loop` 的顺序——回复完整返回后才 `self.session.messages.push(message)`，然后才逐个执行工具。断流时连 `Completion` 都没有，自然不会执行。`tests/stream_resilience.rs` 和 `apps/mako/tests/protocol.rs` 里都专门验证了“半截 `write_file` 不落盘”。

`crates/mako-runtime/src/events.rs`

- `ProgressEvent::ModelRetry`：序列化为 `{"type":"model_retry",...}`，协议说明见 `docs/runtime-protocol.md`。

`crates/mako-runtime/src/control.rs`

- `RuntimeHandle::continue_run()`：先看快照里的目标，`GoalStatus::Paused` 就走 `resume_goal(&GoalLimits::default())`。截图里的情况正是：目标第 1 轮出错 → `run_goal` 把状态设为 Paused、note 写“运行出错，已暂停 …/goal resume 继续”。以前 `/retry` 会以普通任务跑一步，目标的轮数、预算、自动继续都不生效；现在 `/retry`、`/goal resume`、空输入 Enter 三个入口行为一致。
- 只路由 `Paused`：`Blocked`（模型说受阻，需要人回答）和 `BudgetLimited`（需要 `--turns/--tokens` 提高预算）不能用默认参数直接恢复，保持原来的普通 continue，由提示引导用户用 `/goal resume [--turns N]`。

### 4.3 TUI：提示与作废

`crates/mako-tui/src/lib.rs`

- `View::event` 处理 `ModelRetry`：`flush_thinking()` 把半截思考折叠成一行（Ctrl+O 仍能看）；半截正文以“未完成输出（连接中断，已作废）”放进对话；再显示“模型连接中断：…，N 秒后自动重试（第 a/b 次）。中断的这一轮没有执行任何工具，重试不会重复操作。”侧栏日志记一条。
- `failure_hint(error, goal)`：
  - 关键词补上 `读取模型流失败` 和 `connection`——以前截图里的错误匹配不到“网络”分支，只给了通用提示。
  - `goal = true` 时所有分支都给 `/goal resume（或 /retry）继续目标`。
- `RuntimeEvent::Failed`：有目标说明（`goal_note`）时只发**一条**消息：目标说明（已含错误原文）+ 目标版提示。以前是“错误 + /retry 提示”和“目标已暂停 + /goal resume 提示”两条，互相矛盾。

### 4.4 TUI：思考区高度稳定（M-02）

`crates/mako-tui/src/conversation.rs::thinking_lines(text, dropped, expanded, live, width)`

- 以前：`thinking_lines` 返回未折行的 `Line`，调用方再 `wrap_styled`。实时模式先取最后 6 条**原始行**。如果最后 6 条里有一条 300 字的长行，在 60 列窗口里它占 10 行；下一刻它被挤出，高度骤降。画面跟随底部，就表现为“抖”。
- 现在：函数接收 `width`，自己折行。实时模式从最后一条原始行往前，逐条折行、拼到前面，直到凑够 `LIVE_THINKING_LINES`（6）个可见行，然后只取最后 6 个。因为文本只会追加，可见行只多不少，一旦满 6 行，高度就恒定为“标题 + 6”。
- 只折尾部几条原始行，不折全部 64k 字，所以每帧开销与思考总长无关。
- `wrap_styled` 在 `lib.rs`，子模块可以直接 `super::wrap_styled` 调用（Rust 中子模块能访问父模块的私有项）。

`crates/mako-tui/src/lib.rs` 绘制处的滚动锚点：`scroll` 是“距底部的行数”。用户向上翻阅时，内容在下方增减，要保持正在看的那几行不动，需要 `scroll += 新长度 - 旧长度`。以前用 `saturating_sub` 只处理了变长；变短（比如旧版思考区缩回）时画面会被拽动。现在写成 `(scroll + new).saturating_sub(old).max(1)`，两个方向都对，`max(1)` 保证仍处于“翻阅中”状态而不是被弹回底部跟随。

### 4.5 TUI：64k 上限与静默提示（M-03）

- `conversation::THINKING_KEEP_CHARS = 64_000`。`View::push_thinking` 追加思考并维护 `thinking_chars`（增量计数，避免每次 `chars().count()` 扫 64k）；超过 `64k + 8k` 时一次性从头部丢掉多余部分，累加到 `thinking_dropped`。按 8k 批量裁剪是为了摊薄 `String::drain` 的移动成本。
- `Entry::Thinking(String, usize)`：折叠后的思考也带上 `dropped`，所以“▸ 思考 · 100.1k 字”是**真实总字数**；展开时第一行写“…前 36.1k 字未保留…”。
- 标题：`◌ 思考中 · 100.1k 字 · 思考预览已达上限，只显示最近 64k 字`。
- 正文预览（`partial`）同样有 64k 上限（`PARTIAL_PREVIEW_CHARS`），到达时追加一句“预览已达上限，后续内容仍在接收，完成后显示全文”。最终回答来自 `RunResult.text`，本来就是全文。
- `View.last_data`：任何进度事件到达时更新。`activity_line(snapshot, elapsed, thinking, silent)` 在“等模型”阶段且静默 ≥ 15 秒（`SILENT_AFTER`）时追加“· N 秒未收到模型数据”并变黄。执行工具时不显示（工具跑 60 秒是正常的）。这样“147s 还在思考”就能分成两种情况：还在收（没有提示）和卡住（提示越来越大）。卡住超过配置的 `timeout_secs`（默认 180 秒）时，reqwest 的读超时会触发，进而走自动重试。

### 4.6 M-04：100 轮暂停

没有改逻辑。核对结果：

- 提示文字“已连续执行 100 轮模型调用，先暂停在这里；已完成的操作和会话都已保存…”与断流错误完全不同，且走的是 `Completed { paused: true }`，不是 `Failed`。
- 暂停时会话以完整的工具结果结尾（`agent.rs` 循环末尾），继续时不重发用户消息、不重做工具：`tests/interaction.rs::step_limit_pauses_and_continue_resumes_without_a_new_user_message` 覆盖。
- 断流失败后的继续同样不重做工具：`tests/stream_resilience.rs::persistent_interruption_fails_after_the_retries_and_retry_continues` 覆盖。

## 5. 设计决策与取舍

| 决策 | 选择 | 放弃的方案与原因 |
|---|---|---|
| 在哪一层重试 | Agent 主循环 | provider 内部重试：provider 看不到取消令牌和事件通道，无法通知界面作废已显示的内容；也会让 compaction 等内部请求的行为悄悄改变 |
| 怎么识别可重试 | SDK 返回类型 `StreamInterrupted` | 在 Runtime 里匹配错误字符串（“os error”“connection”）：脆弱、依赖平台和 reqwest 版本 |
| 重试次数和间隔 | 2 次，1s/3s | 更多次数：一个持续断网的环境会让用户多等几十秒才看到错误；无间隔：代理切换/唤醒通常需要一两秒恢复 |
| 断流后是否“续传” | 整轮重来 | 把半截思考作为上下文让模型“接着说”：OpenAI 兼容协议没有续传语义，半截工具参数更不能拼接；整轮重来简单且正确，代价是重新生成思考的 token |
| 半截内容怎么显示 | 折叠为一条思考 + “已作废”正文 | 直接清空：用户会以为内容丢了；原样保留：和重试后的回复混在一起 |
| `/retry` 遇到暂停的目标 | 恢复目标 | 维持普通 continue：目标轮数和预算失效，用户还得记住两个命令 |
| 思考上限 | 滚动保留最近 64k | 提高上限或不设上限：内存和每帧折行成本随长度增长；保留开头：正是“看起来卡死”的原因 |
| 实时思考高度 | 固定 6 个可见行 | 按原始行数：长行导致高度跳；固定高度并截断每行：丢内容，窄窗口下几乎看不到东西 |
| 静默阈值 | 15 秒 | 更短：模型在长思考的间隙偶尔停几秒，会频繁闪烁；更长：用户已经开始怀疑卡死 |

## 6. 边界与已知限制

- 重试会**重新生成**整轮思考，token 和时间都要再花一次。截图那种 37.8k 字的思考，重试一次约等于再等 60 秒。
- 只重试连接层错误。服务器返回 200 后在 SSE 里发 `{"error": ...}` 这类业务错误不重试。
- 如果网络持续不可用，三次尝试（约 4 秒加上每次的连接时间）后仍然失败，需要用户处理网络后 `/retry`。
- 目标模式被重试吞掉的中断不计入目标轮数（同一轮内重试）。
- 静默提示只在 TUI。`mako run`（CLI）只打印 `[连接中断] … 自动重试` 一行。
- 我们没法在云端复现 macOS 的 `os error 53`；测试用 TCP RST（Linux 上是 `os error 104`）和服务器提前关闭连接两种方式模拟，走的是同一条 reqwest 错误路径。真实链路（模型、供应商、是否走代理）仍需在 Mac 上补记。

## 7. 测试

| 测试 | 验证什么 |
|---|---|
| `crates/mako-runtime/tests/stream_resilience.rs::interrupted_stream_is_retried_with_the_same_transcript_and_no_repeated_tools` | 两次中断后成功；重发的对话与原请求逐字节相同；之前的工具只执行一次；`ModelRetry` 事件为 (1/2)、(2/2) |
| `…::persistent_interruption_fails_after_the_retries_and_retry_continues` | 三次中断后失败，错误含“连续中断 3 次”和原始 `os error`；`/retry` 从保存的工具结果继续，不重做工具 |
| `…::other_errors_are_not_retried` | HTTP 400 只请求一次 |
| `…::cancel_during_the_retry_wait_stops_at_once` | 等待重试时取消，立即返回 `Cancelled` |
| `…::retry_resumes_a_goal_paused_by_a_broken_stream` | 目标因断流暂停后，`continue_run` 恢复目标并完成 |
| `apps/mako/tests/protocol.rs::broken_streams_are_typed_and_retried_without_side_effects` | 真实 HTTP：带半个 `write_file` 的流被 RST、第二个流干净关闭但缺 `[DONE]`，都被识别为中断并重试；文件没有被写；错误里没有 Key |
| `crates/mako-tui/src/conversation.rs::live_thinking_height_is_stable_with_long_wrapped_lines` | 24 列和 80 列下，中英文长行混排时实时思考区只有一个高度，且每行不超宽 |
| `…::capped_thinking_says_so_and_counts_dropped_text` | 标题显示总字数和“思考预览已达上限”，展开时写明前面未保留多少 |
| `crates/mako-tui/src/lib.rs::long_reasoning_keeps_the_newest_text_and_counts_the_rest` | 100k 字思考：保留最新内容、丢弃最旧内容、总数正确、折叠后仍带 `dropped` |
| `…::model_retry_sets_the_broken_reply_aside` | 重试事件后半截正文标为作废，重试后的思考从头显示 |
| `…::failed_goal_run_points_to_goal_resume_once` | 目标运行失败只出现一次错误，提示 `/goal resume（或 /retry）` |
| `…::activity_line_reports_model_silence` | 静默 40 秒显示“40s 未收到模型数据”，2 秒不显示，执行工具时不显示 |
| `…::scrolled_view_stays_in_place_when_content_below_shrinks` | 向上翻阅时下方内容变短，阅读位置不动 |

PTY 验收：`scripts/acceptance_stream_resilience.py`，本地假服务器发 Qwen 的真实格式（每个思考块都带 `"content":""`），四个场景各起一个真实 `mako tui` 进程：

| 场景 | 新二进制 | 旧二进制（`--expect-bug`） |
|---|---|---|
| abort：思考到一半 RST | 显示自动重试，第 2 次请求的回复到达 | “读取模型流失败”，只发了 1 次请求 |
| goal：`/goal` 连续 3 次 RST，然后 `/retry` | 一条暂停消息指向 `/goal resume`；`/retry` 恢复目标直到“目标已完成” | 同时出现 `/retry` 和 `/goal resume` 两条矛盾提示 |
| cap：85k 字思考后静默 18 秒 | 标题标明上限，最新内容（TAIL_MARK）可见，状态行显示未收到数据 | 停在 64.0k，看不到最新内容，也没有静默提示 |
| jitter：60 列窗口流式输出长短混排思考 | 思考标题到状态行的距离采样 30 次恒为 10 行 | 同一距离在 11～14 行之间跳动 |

运行：`python scripts/acceptance_stream_resilience.py --binary target/release/mako`（需要 `pyte`）。
