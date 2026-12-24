# 交互审批、会话授权与撤销：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版技术方案：按 0.7.0 main 分支代码补写。同目录已有 `implementation-plan.md`（实施计划）和 `code-review.md`，本文侧重原理与取舍 |

## 1. 一句话结论

TUI 下，写文件、执行命令、调用 MCP 工具之前，Runtime 会**暂停当前任务**，生成一个带 `run_id + approval_id` 的审批请求，通过事件和快照告诉界面；界面展示**原始参数**（写文件时附带 diff），用户选择“仅本次允许 / 本次会话允许同类操作 / 拒绝”，再通过 `RuntimeHandle::approve` 回传。批准后只对**这一次调用**放开权限，路径校验等安全检查照常执行。授权只存在内存里，不进会话文件，`/new`、`/resume`、重启都会清空。成功的文件写入会进入一个 10 步的撤销栈，`/undo` 只在文件没被别人改过时才恢复。

## 2. 要解决的问题

早期版本只有启动参数 `--allow-write` / `--allow-shell`：

- 不加参数，模型想改文件就失败，用户只能退出、加参数、重启，丢失上下文。
- 加了参数，模型可以不经确认地做任何事。

我们要的是 Claude Code / Codex 那样的“边干边问”，同时守住几条底线：

1. **授权必须来自用户本人**，不能来自模型回复、项目文件或会话文件。
2. **用户看到的就是将要执行的**：展示原始参数，而不是模型写的摘要。
3. **迟到的点击不能授权别的操作**：用户在 A 的审批框上按 Enter 时，A 可能已经被取消、B 的审批框刚好弹出。
4. **拒绝要有记忆**：模型被拒绝后换个空格再试一次，不应该再弹一次框。
5. 界面只负责“问”，不负责“做”：TUI 不执行文件或命令操作。

## 3. 架构

```mermaid
sequenceDiagram
    participant M as Agent::model_loop
    participant AP as Approvals（runtime 内存）
    participant H as RuntimeHandle
    participant UI as TUI / serve 客户端
    participant T as ToolExecutor
    M->>T: prepare_change(name, args) → FileChange(before, after)
    M->>T: required_permission(name) → Write / Shell / Mcp / Web
    M->>AP: request(call, (workspace, before), permission, token, emit, actor)
    alt 曾被拒绝的相同操作
        AP-->>M: false（不弹框）
    else 已有该能力的会话授权或启动预授权
        AP-->>M: true（不弹框）
    else 需要询问
        AP->>AP: next_id += 1；pending = (request, oneshot::Sender)
        AP->>H: emit ApprovalRequested（进入快照 pending_approval）
        H->>UI: 事件 + 快照
        UI->>H: approve(run_id, approval_id, decision)
        H->>AP: respond(...)：ID 匹配才 send(decision)
        AP-->>M: decision 是 AllowOnce/AllowSession？
    end
    M->>M: validate_before_write()（文件仍是 before？）
    M->>T: execute_approved(name, args)（仍做路径校验）
    M->>AP: record(FileChange)（成功且确有变化时入撤销栈）
```

### 3.1 状态：`Approvals`

位置：`crates/mako-runtime/src/approvals.rs`

```rust
struct State {
    run_id: u64,                 // 当前任务编号
    next_id: u64,                // 审批编号自增
    permissions: Permissions,    // 当前会话授权（含启动预授权）
    startup: Permissions,        // 启动参数给的预授权，/new 时恢复到它
    undo: VecDeque<FileChange>,  // 最近 10 次文件变更
    pending: Option<Pending>,    // 正在等待的那一个审批（最多一个）
    denied: HashSet<(String, String)>, // 本任务内被拒绝的 (工具名, 规范化参数)
}
pub(crate) struct Approvals(Arc<Mutex<State>>);
```

用 `Arc<Mutex<_>>` 是因为三方要共享它：Agent（发起请求）、RuntimeHandle（转交用户回答）、子代理（克隆了父代理的 `Approvals`，共用同一份授权）。锁只在读写状态时短暂持有，**等待用户回答时不持锁**。

### 3.2 阻塞等待：`oneshot` + `select!`

`request()` 创建一个 `tokio::sync::oneshot` 通道，把发送端放进 `pending`，然后：

```rust
let decision = tokio::select! {
    biased;
    _ = cancellation.cancelled() => None,   // 取消优先
    response = receiver => response.ok(),   // 用户回答，或发送端被丢弃
};
```

`oneshot` 恰好表达“一个问题只有一个答案”。模型循环在这里 `await`，整个任务自然暂停，不需要额外的状态机。

`PendingGuard` 实现 `Drop`：无论 `request` 以什么方式结束（回答、取消、future 被丢弃），都会清掉 `pending`，防止残留的审批请求被之后的点击误答。

### 3.3 防止“迟到的点击”

`RuntimeHandle::approve(run_id, approval_id, decision)` 层层检查：

1. Runtime 未关闭、`run_id` 是当前任务、任务没被取消；
2. `Approvals::respond`：`pending` 存在且 `run_id` 和 `approval_id` **都**匹配；
3. `oneshot` 接收端还活着。

任何一步不满足都返回 `false`，什么也不发生。为什么需要两个 ID？`approval_id` 区分同一任务内的不同审批；`run_id` 防止新任务里的 `approval_id` 恰好和旧任务的相同（`next_id` 不随任务重置，但多一层校验成本几乎为零）。

### 3.4 三种决定

| 决定 | 效果 | 生命周期 |
|---|---|---|
| `AllowOnce`（默认选项） | 只执行这一次 | 这一次调用 |
| `AllowSession` | `permissions.grant(kind)`，之后同类能力（Write / Shell / Mcp / Web）不再询问 | 到 `/new`、`/resume`、`/permissions reset` 或进程退出 |
| `Deny` | 不执行；记入 `denied` | 本任务（`start_run` 时清空） |

**默认选中“仅本次允许”**是 2026-12-12 交互复盘时用户的决定：参数完整显示在屏幕上，按 Enter 是有意识的操作；而“会话允许”影响范围大，必须显式选择。

**会话授权按能力（capability）而不是按命令粒度**：允许过一次 `run_command` 后，所有命令都不再询问。为什么不做“只允许 `cargo test`”这种命令级白名单？shell 命令可以用 `;`、`&&`、`$(...)` 拼接，前缀匹配很容易被绕过（`cargo test; rm -rf ~`），要做对需要完整的 shell 解析器。按能力授权语义清晰，用户知道自己授予了什么。

### 3.5 拒绝去重：`operation_key`

模型被拒绝后常常原样或稍作改动重试。`operation_key` 把参数解析成 JSON 再序列化，消除空格和键顺序的差异，`(工具名, 规范化参数)` 命中 `denied` 就直接返回拒绝，不再弹框。工具结果里带 `"denied": true` 和“不要重试或通过其他工具绕过拒绝”，系统提示词里也有“Respect denied operations”。测试 `explicit_denial_is_not_bypassed_by_a_later_session_grant_in_the_same_task` 还确认了：同一任务里先拒绝 A，再对 B 选择“会话允许”，A 依然被拒绝（`denied` 检查在 `permissions` 检查之前）。

### 3.6 系统提示词随审批状态变化

`Agent::enable_approvals` 和 `refresh_system`（`agent/extensions.rs`）会改写系统提示词：

- 非交互：“Unavailable tools cannot be authorized by chat … explain the needed CLI flag”。
- 交互：“Call the needed tool; the host will ask the user for approval … Do not ask the user to restart”，并附上当前会话授权状态。

否则模型会按旧提示词告诉用户“请用 --allow-write 重启”，这正是审批功能要消除的体验。

## 4. 写文件的审批预览与撤销

`FileChange`（`crates/mako-sdk/src/tools/changes.rs`）在审批**之前**由 `prepare_change` 计算出来：

```text
before = 文件现有内容（不存在则 None）
after  = write_file 的 content，或对 before 应用 edit_file 替换后的结果
```

它在三个时刻使用：

| 时刻 | 检查 | 目的 |
|---|---|---|
| 审批界面 | 用 `before` 和参数里的新内容生成 unified diff（`crates/mako-tui/src/approvals.rs` 的 `review_arguments`，基于 `similar` crate） | 用户看到真实改动，而不只是一大段 JSON |
| 执行前 | `validate_before_write`：文件内容仍等于 `before` | 用户审批期间文件被编辑器改了，就停止，避免覆盖用户刚写的东西 |
| `/undo` | 文件内容仍等于 `after`，才恢复 `before`（或删除新建的文件） | 之后又被别人改过就停止，保护外部修改 |

`ApprovalRequest.previous_content` 标注 `#[serde(skip)]`：文件旧内容只在进程内给 TUI 做 diff，**不会序列化**进 `serve` 的 JSONL 事件，避免把可能含密钥的文件内容发给外部客户端。

撤销的边界（写在 `/undo` 的确认文案里）：只撤销最近一次**文件**操作；不撤销命令的副作用；撤销栈只在当前进程内有效，最多 10 步；没有真正变化的写入（`changed() == false`）不入栈。`/undo` 只能由宿主调用（`RuntimeHandle::undo_file`），没有任何模型工具能触发撤销。

## 5. 界面：审批只是前端

`crates/mako-tui/src/approvals.rs` 的 `ApprovalView`：

- 只要快照里有 `pending_approval`，就全屏绘制审批框，并接管所有按键（`run_configurable` 里最先处理）。
- `1/2/3`、`←/→/Tab` 选择，`Enter` 确认，`Esc` 拒绝，`Ctrl+C` 取消整个任务，`PgUp/PgDn` 滚动查看全部参数。
- **终端太小（< 60×18）时只能拒绝**：参数显示不全时允许操作等于盲签，所以 `decision()` 在 `blocked` 时强制返回 `Deny`。
- 子代理发起的审批会显示 `actor`（子代理名），用户知道是谁在请求。

为什么审批状态放进**快照**而不只是事件？事件通道是有界的 broadcast（256 条），慢消费者可能错过 `ApprovalRequested`。如果只靠事件，界面错过后任务会永远卡在等待审批。快照是 `watch` 通道，总能读到最新状态（见 Runtime 控制方案）。

## 6. 生命周期与边界情况

| 场景 | 行为 | 位置 |
|---|---|---|
| 新任务开始 | `start_run`：更新 run_id、清空 denied 和 pending；**保留**会话授权 | `Approvals::start_run` |
| `/new`、`/resume` | `reset_session`：清撤销栈、授权恢复为启动预授权、清 denied | `Agent::reset_conversation_state` |
| `/permissions reset` | `revoke`：授权和**启动预授权**都清零（手动撤销要在会话切换后依然有效） | `Approvals::revoke` |
| 审批等待中取消 | `select!` 返回 None → 不执行，工具结果为 cancelled | `Approvals::request` |
| 审批等待中 Runtime 关闭或所有句柄被释放 | 取消令牌触发，同上，不会挂死 | 测试 `closing_or_dropping_runtime_while_waiting_does_not_execute_or_hang` |
| 恢复旧会话 | 授权不随会话文件恢复，必须重新询问 | 测试 `session_grants_survive_tasks_but_are_scoped_and_do_not_survive_resume` |

## 7. 关键设计决策

| 决策 | 原因 | 放弃的方案 |
|---|---|---|
| 审批在 Runtime 而不是 TUI | 所有前端（TUI、serve/GUI）共享同一套规则；TUI 只返回决定 | 每个前端自己实现：规则不一致，容易出漏洞 |
| 授权只在内存 | 会话文件可以被复制、分享、被模型写入（它在工作区内），不能当作授权来源 | 授权写入会话：恢复别人的会话等于继承别人的授权 |
| 同一时刻最多一个 pending | 工具顺序执行，天然只有一个；界面也只需一个弹框 | 批量审批：用户难以逐项判断 |
| 审批后仍做全部安全校验 | 审批是授予“能力”，不是豁免“规则”；用户批准写 `../x` 也会因路径越界失败 | 批准即放行：一次误点可能越界 |
| `serve --ask-permissions` 复用同一机制 | GUI 客户端通过 `approve` 命令回答 | — |

## 8. 测试

`crates/mako-runtime/tests/runtime.rs`：

- `approvals_gate_side_effects_and_once_does_not_authorize_next_call`
- `session_grants_survive_tasks_but_are_scoped_and_do_not_survive_resume`
- `denial_suppresses_identical_retries_and_cancel_completes_tool_pairs`
- `preauthorized_capability_skips_prompt_but_approved_paths_are_still_validated`
- `closing_or_dropping_runtime_while_waiting_does_not_execute_or_hang`
- `explicit_denial_is_not_bypassed_by_a_later_session_grant_in_the_same_task`
- `new_and_resume_isolate_grants_and_preserve_startup_flags`
- `overwrite_review_rechecks_and_undo_protects_external_edits`

端到端：`scripts/acceptance_approvals.py`（真实二进制在 PTY 中弹出审批、按键选择、检查文件结果）。

## 9. 延伸阅读

- [工作区工具](../../workspace-tools/04-engineering/technical-design.md)：`execute_approved` 与路径校验
- [Runtime 控制与事件](../../runtime-control/04-engineering/technical-design.md)：快照与事件为什么并存
- [MCP](../../mcp/04-engineering/technical-design.md)：`PermissionKind::Mcp`
- 同目录 `implementation-plan.md`、`code-review.md`、`../05-testing/`
