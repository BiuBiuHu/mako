# 会话持久化、恢复与历史：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，覆盖会话文件格式、结构校验、原子保存、检查点、`/new`、`/resume`、历史列表 |

> 0.4.x 的会话安全加固过程记录在 [session-safety](../../session-safety/04-engineering/code-review.md) 目录；本文讲最终的设计。

## 1. 一句话结论

一次对话就是一个 `Session`（`crates/mako-runtime/src/session.rs`），以 JSON 保存在工作区的 `.mako/sessions/conversation-<纳秒时间戳>.session.json`。Agent 在**每一轮模型调用结束后**都保存一次（检查点），保存前必须通过 `Session::validate()` 的结构校验，写入用“临时文件 + 原子 rename”。恢复时校验版本、工作目录、provider/模型，并用**当前进程**重新生成的 system 消息替换文件里的旧 system 消息，所以会话文件不能带来权限。

## 2. 要解决的问题

1. 进程崩溃、断电、Ctrl+Q 后能接着干，不丢已完成的工作。
2. 会话文件可能被手工编辑、被模型写坏（它在工作区里）、被截断，加载时要能识别非法内容，而不是发给 API 换来一个 400。
3. 会话文件包含提示词、文件内容和厂商私有字段，不能被当作授权来源。
4. 用户要能列出最近的会话、选一个继续，或开一个新的。

## 3. 文件格式

```json
{
  "version": 1,
  "provider": "qwen",
  "model": "qwen4-max",
  "workspace": "/abs/path/to/project",
  "messages": [
    {"role": "system", "content": "You are Mako..."},
    {"role": "user", "content": "修复测试", "mako_images": [{"name": "a.png", "...": "..."}]},
    {"role": "assistant", "content": null, "tool_calls": [{"id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{...}"}}], "reasoning_content": "..."},
    {"role": "tool", "tool_call_id": "call_1", "content": "{\"ok\":true,...}"}
  ],
  "todos": [{"content": "运行测试", "status": "in_progress"}]
}
```

- 消息直接复用 SDK 的 `Message` 序列化格式，**几乎就是 OpenAI 请求体里的 messages**。这样保存/加载不需要转换层，厂商私有字段（`reasoning_content` 等，经 `extra` flatten）也原样保留，恢复后可以继续回放给同一个模型。
- 图片字节不进 JSON，存放在 `.mako/images/<sha256>`，消息里只放引用（见图片输入方案）。
- `#[serde(deny_unknown_fields)]`：顶层多出字段就拒绝加载，防止不同版本格式混淆。
- `version: 1`：格式升级时可以识别旧文件。

## 4. 结构校验：`Session::validate`

这是会话模块最核心的函数。它保证保存和加载的对话**一定能被 API 接受**：

```text
第 0 条必须是 system，且只能有这一条 system
遍历每条消息，维护 pending（已发出但还没收到结果的 tool_call id 集合）：
  role == tool：
     必须有 tool_call_id，且必须在 pending 中（移除）
     不能自己再发起 tool_calls
  其它 role：
     pending 必须为空    ← 工具结果必须紧跟在调用之后，中间不能插入别的消息
     role ∈ {system, user, assistant}
     不能有 tool_call_id
     只有 assistant 可以有 tool_calls；每个 id 非空、类型 function、全局唯一 → 加入 pending
结尾 pending 必须为空    ← 不能以“发起了调用但没有结果”结尾
```

**为什么在保存时也校验？** `save()` 第一行就是 `self.validate()?`。如果代码某处有 bug 产生了非法对话，宁可保存失败报错，也不要写出一个下次加载才发现坏掉的文件。这把错误暴露在离 bug 最近的地方。

这也解释了 Agent 主循环里很多看似啰嗦的做法：取消时为每个未执行的工具补一条 cancelled 结果、view_image 的图片作为**整批工具结果之后**的 user 消息追加、插话只在步骤边界投递——都是为了让任意时刻的检查点都能通过这个校验。

测试：`apps/mako/tests/protocol.rs` 的 `rejects_sessions_with_unpaired_or_duplicated_tool_results`。

## 5. 原子保存：`Session::save`

```text
validate()
create_dir_all(parent)
NamedTempFile::new_in(parent)   ← 同目录临时文件（权限 0600，会话含敏感内容，私有正合适）
serde_json::to_writer
flush + sync_all                ← 确保落盘
persist(path)                   ← 原子 rename
```

与工作区工具的写文件逻辑同理（见工作区工具方案 5.2）。注意这里**有意保留** `tempfile` 默认的 `0o600` 权限：会话文件可能包含读过的源码、命令输出，只应当前用户可读。

读取时上限 16 MiB（`take(16 MiB + 1)`）。

## 6. 何时保存：检查点

`Agent::checkpoint()`（`crates/mako-runtime/src/agent.rs`）在以下时刻调用：

| 时刻 | 说明 |
|---|---|
| 模型给出最终回答后 | 正常结束 |
| 一批工具全部执行完后 | 每一轮都落盘；最多丢失“正在进行的这一轮” |
| 计划模式提交计划后 | |
| 子代理结果写回后 | |
| `run_with_control` / `continue_with_control` **出错**时 | 失败也要保存已完成的部分，方便 `/retry` |
| 压缩完成后 | 见上下文压缩方案 |

| 方案 | 取舍 |
|---|---|
| 每轮检查点（采用） | 崩溃最多丢一轮；JSON 全量写一次通常只有几十到几百 KB，开销可接受 |
| 只在任务结束时保存 | 一次 50 轮的任务崩溃就全丢 |
| 追加式日志（JSONL，每条消息一行） | 写入更快，但需要处理“写了一半的行”和“日志 + 压缩”的合并，复杂度高；目前没有性能瓶颈 |
| SQLite | 支持查询，但引入依赖，且会话本身就是一个整体，不需要随机访问 |

`set_session(path, resume=false)` 时要求文件**不存在**（“会话文件已存在，请使用 --resume 或更换 --session 路径”），防止意外覆盖另一份会话。

## 7. 恢复：`Session::load` 与 `set_session(resume=true)`

```text
read(path, workspace):
  ≤ 16 MiB；JSON 合法；version == 1
  session.workspace == 当前 workspace    ← 不能把 A 项目的会话加载到 B 项目
  validate()
load(): provider 和 model 必须与当前一致   ← “会话使用 X/Y，请先按 F2 切换到该模型”
set_session(): loaded.messages[0] = 当前进程生成的 system 消息
```

**为什么替换 system 消息？** 文件里的 system 消息记录的是**当时**的权限声明（“file writes=true”）。如果原样使用，用户这次没加 `--allow-write`，模型也会以为自己可以写。更糟的是，会话文件位于工作区内，可能被篡改来注入指令。用当前进程的配置重建 system 消息，保证权限声明永远反映真实状态。之后 `refresh_system` 还会再叠加项目指令和待办。

**为什么要求模型一致？** `extra` 里的思考签名等私有字段只能回放给同一个模型。如果需要换模型，先恢复会话、再用 F2 切换，`switch_model` 会清空 `extra`（见凭证与模型切换方案）。

授权不随会话恢复：`change_session` 之后调用 `reset_conversation_state`，审批授权回到启动预授权（见交互审批方案）。

## 8. `/new` 与 `/resume`

`RuntimeHandle::new_session` / `resume_session` → `change_session`（`crates/mako-runtime/src/control.rs`）：

- 都要求 Runtime 空闲。
- `/new`（`Agent::new_conversation`）：若当前会话文件还没创建（一条消息都没发），先保存一份，避免丢失空会话路径的语义；然后在**同一目录**生成新的 `conversation-<时间戳>.session.json`，旧文件保留不动。
- `/resume`：TUI 弹出 `crates/mako-tui/src/sessions.rs` 的选择列表，数据来自 `RuntimeHandle::recent_sessions`（`crates/mako-runtime/src/history.rs`）。
- 两者都 `reset_conversation_state`：退出计划模式、清插话队列、清待发送图片、重置 MCP 项目信任、重置审批，system 消息回到基础版本。
- 发出 `RuntimeEvent::SessionReset`，TUI 清空对话区。TUI 在调用 `new_session()` 后**立即**用同一个 `sequence` 重置界面，这样在读取下一个按键之前界面已经是新会话；稍后到达的同序号 `SessionReset` 事件会被忽略。这修掉了“/new 后马上输入，第一条消息被清屏吞掉”的问题。

### 8.1 历史列表：`recent_sessions`

- 扫描 `.mako/sessions` 和旧目录 `.han-agent/sessions`（产品更名前的兼容）。
- 只要 `*.session.json` 的普通文件，排除当前会话，按修改时间倒序。
- 每个文件都用 `Session::read` 完整校验，坏文件直接跳过（不让一个坏文件弄坏整个列表）。
- 标题取第一条 user 消息的前 40 个词、100 个字符；最多 50 条。

### 8.2 恢复路径的限制：`checked_path`

`resume_session(path)` 只接受这两个目录下、`.session.json` 结尾、经过工作区路径校验（无 `..`、无符号链接）的普通文件。即使 GUI 客户端传来任意路径，也不能让 Runtime 去读工作区外的文件。

## 9. 与 TUI 启动的关系

`apps/mako/src/ui.rs` 的 `launch`：

- 没有指定 `--session` 时，自动生成 `.mako/sessions/conversation-<纳秒>.session.json`，所以 TUI 的每次对话默认都会被保存。
- 工作区偏好 `.mako/ui.json`（`apps/mako/src/preferences.rs`）记住上次用的 provider、model 和会话相对路径。它不含任何凭证或权限，大小 ≤ 4 KiB。
- 启动后 `restore_transcript` 把会话里的 user/assistant/tool 消息还原到界面（工具结果还原为折叠条目）。

`run` / `chat` 默认不保存，需要显式 `--session PATH`，`--resume` 继续。

## 10. 边界与已知限制

- 会话文件随工作区存在，没有全局会话目录。用户级的 `~/.mako/` 只放配置，Mako 不往里写状态。
- 没有会话分叉、回退到某一轮（rewind）功能。
- 撤销栈和审批授权不持久化（有意为之）。
- 会话文件明文保存，包含读过的文件内容和命令输出；`.mako/` 是否加入 `.gitignore` 由用户决定。
- 单文件 16 MiB 上限，超长会话需要 `/compact` 或新会话。

## 11. 测试

- `apps/mako/tests/protocol.rs`：`rejects_sessions_with_unpaired_or_duplicated_tool_results`、`step_limit_checkpoints_complete_tool_batch_and_can_resume_with_new_permissions`、`http_tool_loop_preserves_ciphertext_results_and_resumable_session`
- `crates/mako-runtime/tests/runtime.rs`：`cancellation_completes_pending_tool_pairing_and_saves_a_resumable_session`、`new_and_resume_isolate_grants_and_preserve_startup_flags`
- `crates/mako-runtime/tests/extensions.rs`：`project_reload_history_new_session_and_permission_revoke_are_real`
- PTY：`scripts/acceptance_sessions.py`

## 12. 延伸阅读

- [Agent 主循环](../../agent-loop/04-engineering/technical-design.md)：检查点的调用位置
- [上下文压缩](../../context-compaction/04-engineering/technical-design.md)：压缩如何改写会话
- [交互审批](../../interactive-approvals/04-engineering/technical-design.md)：为什么授权不进会话
