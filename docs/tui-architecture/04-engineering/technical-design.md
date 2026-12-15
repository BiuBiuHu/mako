# TUI 架构与交互模型：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，覆盖事件循环、输入路由（交互状态）、View 状态、渲染与缓存、滚动锚点、命令体系 |

> 相关的局部方案：[工具折叠与思考显示](../../collapsible-tools/04-engineering/technical-design.md)、[上下文占用状态栏](../../context-usage/04-engineering/technical-design.md)、[运行中插话](../../mid-run-steering/04-engineering/technical-design.md)、[交互 P0 快修](../../interaction-redesign/04-engineering/p0-quick-fixes.md)。早期界面迭代记录在 `docs/coding-workbench/`、`docs/tui-usability/`。

## 1. 一句话结论

`mako-tui`（`crates/mako-tui/src/lib.rs`）是一个**纯前端**：它不执行任何工具、不读写凭证、不构造 provider，只做三件事——把 Runtime 的事件折算成屏幕上的 `View` 状态、把键盘鼠标输入路由成 `RuntimeHandle` 的调用、以每秒约 30 帧的节奏重绘。主循环是一个 `tokio::select!`，同时等待三个来源：100 ms 的定时器、Runtime 事件、终端输入。输入按“审批框 > 弹窗 > 主界面”的优先级路由，主界面再根据“Runtime 是否在运行”决定 Enter 是提交新任务还是插话。

## 2. 要解决的问题

1. Agent 可能运行很久，界面必须一直响应（滚动、取消、插话、回答审批）。
2. 模型流式输出非常频繁（每秒几十个片段），不能每个片段都完整重排版 Markdown。
3. 用户在阅读历史时，新内容到来不能把视线“拽走”。
4. 同一个按键在不同状态下含义不同（Esc 在弹窗中是关闭，在运行中是取消；Enter 在审批时是确认）。
5. 终端是脆弱的：raw mode、alternate screen、鼠标捕获在异常退出或切到子页面后必须恢复。

## 3. 架构

```mermaid
flowchart TD
  subgraph loop["run_configurable 主循环（tokio::select!）"]
    TICK["tick：100ms<br/>驱动动画与计时"]
    EV["events.recv()<br/>Runtime 广播事件"]
    TERM["read_terminal_event()<br/>键盘/鼠标/粘贴"]
  end
  EV -->|"View::event()"| VIEW["View（全部界面状态）"]
  TERM -->|"输入路由"| ROUTE{"当前交互层"}
  ROUTE -->|"pending_approval"| APPROVAL["ApprovalView：1/2/3、Enter、Esc"]
  ROUTE -->|"popup"| POPUP["弹窗：滚动、Esc、Y 确认撤销"]
  ROUTE -->|"主界面"| MAIN["Editor / 快捷键 / 斜杠命令"]
  APPROVAL -->|"runtime.approve()"| RT["RuntimeHandle"]
  MAIN -->|"submit / steer / cancel / continue_run / 命令"| RT
  RT -->|"broadcast"| EV
  VIEW -->|"≥33ms 才重绘"| DRAW["View::draw(frame, snapshot)"]
  SNAP["runtime.snapshot()"] --> DRAW
  SNAP --> ROUTE
```

### 3.1 主循环

位置：`run_configurable`

```rust
loop {
    if 距上次绘制 ≥ 33ms { terminal.draw(|f| view.draw(f, &title, &runtime.snapshot())) }
    tokio::select! {
        _ = tick.tick() => {},
        event = events.recv() => /* view.event(event) 或 Lagged 恢复 */,
        event = read_terminal_event() => /* 输入路由 */,
    }
}
runtime.shutdown().await;
```

- **绘制节流**：事件可能一毫秒来好几个，每个都重绘会占满 CPU。33 ms（约 30 FPS）的最小间隔对人眼足够流畅。`tick` 保证没有事件时（等待模型首字）也会定期重绘，让“思考中”动画和计时器继续走。
- **一个输入源**：`read_terminal_event` 用 `crossterm::event::poll(Duration::ZERO)` + 16 ms 睡眠轮询，而不是 `EventStream`。早期版本在多个页面各自创建 `EventStream`，切换设置页后出现“输入失效”；统一为一个非阻塞入口后问题消失（见 architecture.md）。
- **Restore 守卫**：`struct Restore` 的 `Drop` 关闭括号粘贴和鼠标捕获并 `ratatui::restore()`，任何路径退出（包括 `?` 提前返回和 panic 展开）都能把终端恢复原样。

### 3.2 输入路由：三层交互状态

按键处理不是一个大 `match`，而是按**交互层**分流，上层截获时下层看不到这个按键：

| 层 | 判断条件 | 可用按键 | 设计理由 |
|---|---|---|---|
| 1. 审批 | `runtime.snapshot().pending_approval.is_some()` | 1/2/3、←→Tab、Enter 确认、Esc 拒绝、Ctrl+C 取消任务、PgUp/PgDn、Ctrl+Q | 审批是阻塞性的，必须最先处理；**用快照判断**而不是本地标志，错过事件也不会让审批框消失 |
| 2. 弹窗 | `view.popup.is_some()` | Esc/F1/F5 关闭、Y 确认撤销、滚动、Ctrl+C、Ctrl+Q | 帮助、详情、`/undo` 确认等 |
| 3. 主界面 | 其它 | 编辑器、快捷键、Enter 提交 | 见下 |

主界面中的 **Enter** 再按以下顺序决策（这就是“交互状态机”在代码中的落点）：

```text
输入为空 && 上次暂停 && 不在运行     → continue_run()（从暂停处继续）
"/model" | "/key"                    → 打开设置页
运行中 && 斜杠命令 && 不在只读白名单  → 拒绝，提示“要等当前任务结束”，草稿保留
"/new" "/undo" "/resume" "/tools" "/copy" "/theme" "/retry" "/image" "/search"
                                     → TUI 本地处理或调用对应 Runtime 方法
运行中 && 有图片附件                  → 拒绝（插话只支持文字）
其它斜杠命令                          → commands::execute()
运行中                               → steer(run_id, text)；若此刻任务刚结束则改为 submit
空闲                                 → submit_with_images(text, images)
```

几个由 2026-12-12 交互复盘定下的规则：

- **Esc 的优先级**：先关弹窗、再清空正在输入的斜杠命令，最后才是取消运行。取消时保留已经流出的半截回答并标注“已中断”。
- **运行中只允许只读命令**（`commands::allowed_while_running`）：`/help /status /context /tools /theme /search /copy /image /model /key`，以及不带参数的 `/permissions`、`/mcp`。其它命令给出准确提示而不是排队。
- **Ctrl+Q 运行中需 2 秒内按两次**（`quit_armed`），避免误触直接取消任务退出。
- **steer 与 submit 的竞态**：用户按 Enter 时快照显示“运行中”，但任务可能恰好在这一刻结束，`steer` 会失败。代码在 `steer` 失败后再看一次快照，若已不在运行就改为 `submit`，用户的输入不会丢失。

> 现状说明：斜杠命令仍以字符串形式在 TUI（`commands.rs`）、Runtime（`mode_command`、`strip_prefix("/skill ")` 等）两层解析，这是交互复盘中定位的根因之一。P1 计划改为类型化 `RuntimeCommand`，goal mode PR 中的 `RuntimeCommand::Goal` 是第一个落地的例子。

### 3.3 `View`：界面状态全集

`struct View` 把所有界面状态放在一起，主要字段分组：

| 分组 | 字段 | 说明 |
|---|---|---|
| 对话 | `messages: VecDeque<Entry>`、`partial`、`thinking`、`last_answer` | `Entry` 是 Text / Tool / Thinking（见 collapsible-tools 方案）；`partial` 是正在流式输出的正文；`thinking` 是本轮思考 |
| 工具侧栏 | `tools`、`details`、`show_tools`、`tools_focused` | 右侧执行记录；F5 详情 |
| 输入 | `editor: Editor` | 基于 `tui-textarea`，含历史、草稿、图片附件、错误提示 |
| 滚动 | `scroll`、`scroll_max`、`anchor`、`rendered` | 见 4.2 |
| 模式 | `plan_mode`、`plan_pending`、`paused`、`expand_tools`、`select_mode`、`light` | |
| 弹层 | `popup`、`popup_scroll`、`confirming_undo`、`approval` | |
| 同步 | `last_sequence` | 已处理的最大事件序号 |

`VecDeque` 配合 `push()` 限制内存：每条最多 64 000 字符（超出标注“界面显示已截断”），每个队列最多 200 条，同时过滤掉控制字符（防止模型输出的终端转义序列破坏界面）。完整内容仍在会话文件里。

### 3.4 `View::event`：事件 → 状态

- 第一行：`if event.sequence <= self.last_sequence { return; }` —— 去重和快照恢复的关键（见 Runtime 控制方案 3.3）。
- `ModelTextDelta`：先 `flush_thinking()`（正文开始意味着思考结束，把思考折叠成一个条目），再追加到 `partial`；尚无正文时忽略纯空白片段（Qwen 问题的 TUI 侧防线）。`partial` 和 `thinking` 都有 64 000 字符上限。
- `StepStarted`：把上一轮的 `partial` 定稿为一条“### Mako”消息。
- `ToolStarted` / `ToolFinished`：按 `call_id` 配对，更新同一个工具条目。
- `SteeringDropped`：任务结束前没送达的插话放回输入框（仅当输入框为空）。
- `Completed`：`paused` 时设置 `view.paused`，让空 Enter 可以继续；计划模式下追加 `/approve` 提示。
- `Failed`：`failure_hint()` 按错误内容给出建议（401/403 提示 F3 检查 Key，限流/超时提示稍后 `/retry`）。

## 4. 渲染

### 4.1 布局

```text
┌ 标题栏（4 行）：provider/model · 状态 · 权限 · 上下文占用 ┐
│ 对话区（Min 1）                         │ 工具侧栏（F4）│
│   ...                                  │               │
├ 输入区（3..8 行，随内容增高）──────────────────────────┤
└ 底部提示（1 行）──────────────────────────────────────┘
```

审批或弹窗存在时直接 `Clear` 全屏绘制它们，返回，不画主界面。

### 4.2 Markdown 缓存与滚动锚点

对话区要把所有消息渲染成 Markdown（`tui-markdown`）再按宽度换行，这是最贵的操作。

- **缓存**：`rendered: Option<(width, Vec<Line>)>`，由 `render_conversation` 一次性生成（已定稿消息 + 本轮思考 + 生成中的 `partial`）。只有内容变化（`invalidate()` 清空缓存）或终端宽度变化时才重新渲染；没有变化的帧（定时器驱动的动画帧、滚动）直接复用缓存。
- **与绘制节流配合**：流式期间每个文本片段都会 `invalidate()`，但真正的重渲染只发生在 `draw()` 里，而 `draw()` 最多每 33 ms 一次。所以一秒内即使收到上百个片段，也最多重排约 30 次。
- **滚动以“距底部行数”计**：`scroll == 0` 表示跟随最新内容。新内容到来时，跟随模式自然显示新内容。
- **阅读锚点**：如果用户正在往上翻看（`scroll > 0`），消息变化时记录 `anchor = (宽度, 旧总行数)`；重新渲染后把新增的行数加到 `scroll` 上，于是用户正在看的那几行**保持在屏幕原位**。宽度变了则放弃锚点（换行方式变了，行数不可比）。测试：`scrolling_is_bounded_and_preserves_reading_position_on_new_answer`。
- CJK 字符宽度用 `unicode-width` 计算，按显示宽度换行，样式在换行时保留。
- 代码围栏：渲染前调整，未闭合的围栏会被补齐，避免一个截断的工具输出吞掉后面所有消息（测试：`unclosed_tool_or_user_fence_does_not_corrupt_following_message`）。

| 方案 | 取舍 |
|---|---|
| 整体缓存 + 失效标记 + 绘制节流（采用） | 实现简单；空闲和滚动时零成本；流式时重排频率被 30 FPS 封顶 |
| 逐条消息缓存，只重排流式尾部 | 流式期间更省，但需要维护每条消息的行偏移；在超长对话里才有明显收益，列为优化方向 |
| 每帧全部重排 | 长对话下明显卡顿 |

### 4.3 状态栏信息来自快照

状态、阶段（“等待模型 / 执行 run_command / 等待审批”）、权限、模型、上下文占用都从 `runtime.snapshot()` 读，而不是 `View` 自己维护。快照永远是最新的，界面不会和 Runtime 的真实状态脱节。

## 5. 命令体系

`crates/mako-tui/src/commands.rs`：

- `NAMES`：所有斜杠命令，用于 Tab 补全（输入 `/` 开头时按 Tab 补全第一个匹配项）。
- `help()`：帮助文本（F1 或 `/help`）。
- `execute()`：只读查询类命令（`/status`、`/permissions`、`/history`、`/project`、`/skills`、`/mcp` 等），返回文本显示在弹窗；`/plan`、`/approve`、`/skill`、`/agent`、`/compact`、`/init` 通过 `runtime.submit` 提交，输出显示在对话流里。

TUI 本地处理的命令（直接在 `run_configurable` 中）：`/new`、`/undo`（先预览再 Y 确认）、`/resume`（会话选择器）、`/copy`（OSC 52 写剪贴板）、`/theme`、`/retry`、`/image`、`/search`、`/tools`。

## 6. 子页面与终端状态

F2/F3（模型、Key）、`/resume` 是独立的全屏页面，各自读取按键。从子页面返回时 `configure()` 重新启用 raw mode、alternate screen、括号粘贴、鼠标捕获并清屏。F6 “选择模式”会**释放鼠标捕获**，让终端原生的拖选复制可用，同时开启 DECSET 1007 让滚轮仍滚动对话，详见 [mouse-wheel-scroll](../../mouse-wheel-scroll/04-engineering/technical-design.md)。

## 7. 关键设计决策

| 决策 | 原因 | 放弃的方案 |
|---|---|---|
| TUI 不执行任何副作用 | 审批、权限、撤销逻辑在 Runtime，所有前端共享；TUI 可被 GUI 替换 | TUI 内直接写文件：前端之间行为不一致 |
| 用快照判断审批/状态，用事件画增量 | 错过事件不会卡死；增量又保证流畅 | 只用事件：错过即错乱 |
| 按层路由输入 | 每层的按键语义独立，新增弹层不会意外影响主界面 | 一个大 match 加各种 if：难以推理 |
| Ratatui + crossterm | 纯 Rust、跨平台（含 Windows 控制台）、无需 ncurses | 基于 web 的终端 UI：需要浏览器；ncurses：Windows 支持差 |

## 8. 边界与已知限制

- 对话区没有条目级焦点（不能选中某一个工具调用单独展开），只能 Ctrl+O 全局切换。
- 没有完整 GFM 表格和语法高亮。
- `/search` 只搜当前渲染出的文本，折叠的工具输出搜不到。
- 运行中不能排队斜杠命令。

## 9. 测试

`crates/mako-tui/src/lib.rs` 底部的单元测试用 Ratatui 的 `TestBackend` 在内存里绘制并断言屏幕文本：

- `ignores_old_events_after_snapshot_recovery`
- `scrolling_is_bounded_and_preserves_reading_position_on_new_answer`
- `cancel_keeps_streamed_text_and_pause_enables_continue`
- `only_read_only_commands_run_during_a_task`
- `reasoning_streams_live_then_folds_before_the_answer`
- `tool_calls_fold_to_one_line_and_ctrl_o_expands_them`
- `renders_runtime_results_and_tool_activity_in_small_and_normal_terminals`

端到端 PTY 验收（`pyte` 虚拟终端 + 真实二进制 + 本地假模型）：`scripts/acceptance_workbench.py`、`acceptance_folding.py`、`acceptance_tui.py` 等。

## 10. 延伸阅读

- [Runtime 控制与事件](../../runtime-control/04-engineering/technical-design.md)
- [交互审批](../../interactive-approvals/04-engineering/technical-design.md)：审批框
- [凭证与模型切换](../../credentials-model-switching/04-engineering/technical-design.md)：F2/F3 页面
