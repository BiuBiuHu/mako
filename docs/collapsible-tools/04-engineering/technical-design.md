# 工具调用折叠、思考过程显示与输出复制：技术设计

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-13 | 初版：工具折叠、思考显示、F6 与 `/copy` |
| v1.0 | 2026-12-24 | 按统一结构整理，补充数据流、关键代码路径、限制与测试对照 |

## 1. 结论

对话区不再是一串拼好的文字，而是一组**有类型的条目**：文字、工具调用、思考。每个条目保存原始数据，画到屏幕时才决定显示一行还是全部。因此折叠和展开只是换一种画法，不需要重新请求或重新拼接。复制则把鼠标交还给终端（F6），或通过 OSC 52 直接写进剪贴板（`/copy`）。

## 2. 背景与问题

用户反馈三件事：执行中工具输出刷满对话、真正的回答被淹没；模型思考时界面一直显示“生成回复中”，看不到在想什么；对话里的文字无法用鼠标选中复制。三者都落在 TUI 对话区，一起处理。

## 3. 架构与数据流

```mermaid
flowchart LR
  S[SDK<br/>StreamDelta] --> R[Runtime<br/>ProgressEvent]
  R -- ToolStarted --> A["新建 Entry::Tool，状态 Running"]
  R -- ToolFinished --> B["按 call_id 找到同一条，回填结果"]
  R -- ReasoningDelta --> C["live 思考文本"]
  C -- 正文或工具开始 --> D["Entry::Thinking"]
  R -- ModelTextDelta --> E["Entry::Text"]
  A & B & D & E --> V["View.messages<br/>VecDeque&lt;Entry&gt;"]
  V --> W{"expand_tools ?"}
  W -- 否 --> X[一行摘要]
  W -- 是 --> Y[最多 40 行正文]
```

按 `call_id` 回填，而不是假设结果按顺序到达：团队模式下几个队友的工具会交错完成，Code Mode 的嵌套调用也会穿插在外层调用之间。

## 4. 工具调用折叠

### 做法

- 对话队列从 `VecDeque<String>`（拼好的 markdown）改为 `VecDeque<Entry>`，`Entry` 为 `Text`、`Tool`、`Thinking` 三种（`crates/mako-tui/src/conversation.rs`）。
- `ToolStarted` 新建一条 `Tool` 条目；`ToolFinished` 按 `call_id` 找到对应条目回填状态和输出，不再另起一条消息。
- 默认折叠为一行：`▸ ✓ run_command · cargo test · 退出码 101`。图标区分执行中 `…`、成功 `✓`、失败 `✗`；失败、拒绝、取消、非零退出码会写在行尾，折叠时也能一眼看到。
- **Ctrl+O** 全局切换展开/收起。展开时显示最多 40 行输出（截断处补齐代码围栏，避免吞掉后面的条目），完整内容仍用 F5 查看。
- 连续的折叠条目之间不留空行，读起来像一份紧凑的操作清单。
- 恢复会话时，历史里的工具结果也还原为折叠条目。

### 为什么这样做

| 方案 | 取舍 |
| --- | --- |
| 全局 Ctrl+O 切换（采用） | 不需要“选中某一条”的焦点系统，键位与 Claude Code 一致，实现集中在渲染层 |
| 每条单独展开（光标选中再回车） | 对话区目前没有条目级焦点和导航，需要先做选择模型，改动大；可在后续结构化对话里再加 |
| 只删掉对话里的工具输出、全部放 F5 | 失败原因也被藏起来，用户无法判断进度 |
| 失败自动展开 | 一次失败的 `cargo test` 可能上百行，仍会刷屏；行尾的结果摘要已经足够提示，需要细节再 Ctrl+O |

### 影响

- `/search` 只搜索当前渲染出的文字：折叠状态下搜不到工具输出，展开后可以搜到。
- 右侧“执行记录”面板与 F5 详情保持不变。

## 5. 思考过程实时显示

### 原因

OpenAI 兼容流把思考内容放在 `delta.reasoning_content`（部分厂商为 `reasoning`）。SDK 原先只把 `delta.content` 交给进度回调，思考内容只累积进消息的 `extra` 字段用于回放，界面收不到任何事件，因此一直显示“正在生成回复或文件内容”。

### 做法

- SDK 新增 `StreamDelta::{Text, Reasoning}` 与 `ModelProvider::complete_streaming`。它的默认实现调用原有的 `complete_with_progress`，所以已有的自定义 provider 不用改，只是不报告思考内容。`OpenAiCompatible` 覆盖它，在收到 `reasoning_content`/`reasoning` 时发出 `Reasoning`，同时照旧把思考内容保存进 `extra`。
- Runtime 新增进度事件 `ReasoningDelta`，JSONL 宿主也能收到。
- TUI 在思考期间显示“◌ 思考中 · N 字”，并用灰色显示最后 6 个**可见行**（先按终端宽度折行再取尾部，高度稳定；思考超过 64k 字后只保留最近 64k 字并在标题标明，见 [stream-resilience](../../stream-resilience/04-engineering/technical-design.md)）；状态行改为“正在思考”。一旦开始输出正文、开始调用工具、进入下一轮或任务结束，这段思考就折叠成一行“▸ 思考 · N 字”，用 Ctrl+O 展开全文。

### 为什么这样做

- Qwen（DashScope 兼容模式）在每个思考片段里都带一个 `"content": ""`。如果把空字符串当作“正文开始”，思考会在每个片段处被切断、折叠成几十条“思考 · 3 字”。SDK 不转发空的正文/思考片段；TUI 只在出现非空白正文时才结束思考块，两层都防住。`scripts/acceptance_qwen_reasoning.py` 用仿 Qwen 的 SSE 流（细碎思考片段、空 content、`reasoning_content: null` 切换、分片的工具参数、`choices: []` 的 usage 块）在真实 PTY 里验证：思考始终只有一块，字数与发送的一致，会话里保存的思考全文可回放。
- 不改 `complete_with_progress` 的签名：它是公开 trait 方法，直接改会破坏下游实现。新增带默认实现的方法可以向后兼容。
- 实时只显示末尾几行：长思考可能有几千字，全部展开会把正文挤出屏幕；Ctrl+O 可以看全部。
- 思考内容不写进会话的可见历史（`/history`、导出）：它本来就只在 `extra` 里供同一厂商回放，切换模型时会被清除，这一点不变。

## 6. 输出复制

### 原因

TUI 开启了鼠标捕获（为了滚轮滚动），终端会把鼠标拖动交给程序，而不是自己做文字选择，所以无法选中复制。

### 做法

- **F6 选择模式**：关闭鼠标捕获，终端恢复原生拖选复制；底栏提示“选择模式”，再按 F6 恢复滚轮。进入设置页再返回时，鼠标捕获照常恢复。
- **/copy**：通过 OSC 52 转义序列把最后一条回答放进系统剪贴板，在 SSH 远程上也能用。终端不支持 OSC 52（如 macOS 自带终端）时会提示改用 F6。

### 为什么这样做

| 方案 | 取舍 |
| --- | --- |
| F6 切换鼠标捕获 + /copy（采用） | 不增加依赖；F6 在所有终端都有效，/copy 覆盖“复制整条回答”这个最常见的需求 |
| 永久关闭鼠标捕获 | 失去滚轮滚动对话 |
| 只提示按住 Shift/Option 拖选 | 各终端的修饰键不同（Windows Terminal 是 Shift，iTerm2 是 Option），Terminal.app 等不一定支持 |
| 引入系统剪贴板库（arboard 等） | 需要额外的原生依赖（Linux 上要 X11/Wayland），SSH 远程时写的是远端剪贴板，没有意义 |

## 7. 关键代码路径

| 位置 | 函数或类型 | 做什么 |
|---|---|---|
| `crates/mako-tui/src/conversation.rs` | `Entry` | 三种条目：`Text`、`Tool`、`Thinking(文本, 已丢弃字数)` |
| 同上 | `ToolEntry::started` | 从参数里挑出最能说明问题的一项作为摘要：命令、搜索模式、路径、网址、搜索词，脚本则取第一行非空代码，最多 80 个字符 |
| 同上 | `ToolEntry::finish` | 把结果归纳成行尾的几个字，判断顺序是：已拒绝、已取消、退出码、错误信息。成功时留空，让异常更显眼 |
| 同上 | `ToolEntry::header` | 画折叠行。`call_id` 含 `CODE_CALL_MARK` 时缩进，显示为 `↳` |
| 同上 | `ToolEntry::body` | 展开的正文，最多 `EXPANDED_LINES`（40）行。截断处如果有没闭合的代码围栏就补上，否则后面的条目会全部变成代码 |
| 同上 | `thinking_lines` | 思考的三种画法：折叠、实时、展开。实时状态**先折行再取最后 6 行**，高度才不会跳动 |
| 同上 | `osc52`、`base64` | 生成写剪贴板的转义序列 |
| `crates/mako-tui/src/lib.rs` | `View::expand_tools` | 全局开关，由 Ctrl+O 切换 |

渲染结果缓存在 `View::rendered`，宽度变化时重算；内容变化或按 Ctrl+O 时清空缓存，下一帧重新画。这样滚动和输入时不必反复解析 Markdown。

## 8. 限制

- 只能全部展开或全部收起，不能单独展开一条。
- 展开时每条最多 40 行，完整内容用 F5 查看。
- 思考超过 64k 字时只保留最近的部分，标题会注明。
- `/copy` 依赖终端支持 OSC 52，程序无法得知是否成功。

## 9. 测试

| 测试 | 覆盖 |
|---|---|
| `folded_line_summarises_target_and_outcome` | 折叠行的摘要和结果 |
| `long_output_is_cut_with_a_closed_fence` | 截断后代码围栏闭合 |
| `thinking_folds_to_one_line_and_live_view_shows_only_the_tail` | 思考的折叠与实时显示 |
| `live_thinking_height_is_stable_with_long_wrapped_lines` | 实时显示的高度稳定 |
| `capped_thinking_says_so_and_counts_dropped_text` | 超出上限时如实注明 |
| `base64_matches_rfc4648_vectors` | 剪贴板编码 |
| `tool_calls_fold_to_one_line_and_ctrl_o_expands_them` | 从事件到画面的完整流程 |

- 单元测试：工具条目折叠/展开与结果回填、长输出截断并补齐代码围栏、思考实时末尾与折叠、base64/OSC 52 编码、SDK 流里思考与正文分开发出且仍保留在 `extra`。
- PTY 验收 `scripts/acceptance_folding.py`（本地 SSE fixture）：实时思考、状态显示“正在思考”、工具与思考折叠、Ctrl+O 展开/收起、F6 切换、/copy 输出正确的 OSC 52 序列。其余 PTY 验收脚本照常通过。
- 未在真实模型上验证；Qwen 等厂商的思考字段名以 `reasoning_content` 为主，如遇其他字段名需要补充。
