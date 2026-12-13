# Runtime 控制层、事件与快照、JSONL 协议：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，覆盖 `RuntimeHandle`、事件/快照双通道、单任务调度、取消与关闭、`serve` 子进程协议 |

> 协议的使用说明（命令和事件的 JSON 样例）见 [runtime-protocol.md](../../runtime-protocol.md)。本文解释它**为什么这样设计、内部怎么实现**。

## 1. 一句话结论

`RuntimeHandle`（`crates/mako-runtime/src/control.rs`）是所有前端（TUI、`run`/`chat`、`serve`）与 Agent 之间唯一的门面。它把一个需要 `&mut` 独占访问的 `Agent` 包装成**可克隆、可并发调用**的句柄：任务在后台 tokio 任务中运行，前端通过 **broadcast 事件流**获得有序的增量变化，通过 **watch 快照**随时读取完整的当前状态。同一时刻只允许一个任务；每个任务有递增的 `run_id`，取消、审批、插话都必须带上它，防止过期的操作作用到新任务。`serve` 子命令把这一切原样映射成 stdin/stdout 上的 JSONL。

## 2. 要解决的问题

1. `Agent::run_with_control` 需要 `&mut self` 并可能运行几十分钟；前端在这期间要能取消、回答审批、插话、读状态、画进度。
2. 前端可能不止一个（TUI 自身 + 未来的 GUI 观察者），也可能一个都没有（脚本模式）。
3. 前端可能处理得慢（终端渲染卡顿），不能因此拖慢 Agent。
4. 前端可能错过事件，必须有办法“对齐”到正确状态，而不是永远卡在错误画面上。
5. 用户的操作可能“迟到”：按下取消时任务刚好结束、新任务刚好开始。
6. 进程退出、前端崩溃时，正在执行的命令和 MCP 子进程要被清理。

## 3. 架构

```mermaid
flowchart LR
  subgraph Frontends
    TUI["TUI 事件循环"]
    CLI["run / chat"]
    SERVE["serve（bridge.rs）"]
  end
  subgraph RuntimeHandle["RuntimeHandle（Clone）"]
    INNER["Arc&lt;Inner&gt;"]
    LIFE["Arc&lt;ClientLifetime&gt;<br/>最后一个句柄 drop → cancel"]
  end
  subgraph Inner
    AGENTM["tokio::Mutex&lt;Agent&gt;"]
    STATE["std::Mutex&lt;State&gt;<br/>snapshot / active token / closed"]
    BC["broadcast::Sender&lt;EventEnvelope&gt;（容量 256）"]
    W["watch::Sender&lt;RuntimeSnapshot&gt;"]
    AP["Option&lt;Approvals&gt;"]
    ST["Steering 队列"]
  end
  TUI -->|"submit / cancel / approve / steer"| INNER
  CLI --> INNER
  SERVE -->|"dispatch(RuntimeCommand)"| INNER
  BC -->|"subscribe()"| TUI
  W -->|"snapshot() / watch()"| TUI
  BC --> SERVE
  BC --> CLI
```

### 3.1 两把锁，各管一件事

| 锁 | 类型 | 保护什么 | 为什么是这种锁 |
|---|---|---|---|
| `agent` | `tokio::sync::Mutex<Agent>` | Agent 本体 | 任务执行期间要跨 `.await` 一直持有，只能用异步锁 |
| `state` | `std::sync::Mutex<State>` | 快照、当前任务的取消令牌、关闭标志 | 只做短小的同步修改，从不跨 `.await`；std 锁更快，也能在同步回调 `emit` 里使用 |

前端的“只读查询”（如 `transcript()`、`project()`）用 `agent.try_lock()`：拿不到锁说明任务正在运行，直接返回“任务执行中，请稍后”，**永远不会让界面线程等待一个几分钟的任务**。

### 3.2 单任务调度：`start()`

```text
lock(state)
  ensure !closed && active.is_none()      ← 忙时明确拒绝，不排队
  run_id += 1
  approvals.start_run(run_id)
  status = Running；清空 last_result / last_error
  active = Some(child_token)               ← 子令牌，挂在 ClientLifetime 根令牌下
  清空插话队列（旧任务的插话不能漏进新任务）
  emit(Started)
unlock(state)
tokio::spawn(async {
  lock(agent).await
  outcome = catch_unwind(agent.run_with_control(prompt, token, progress)).await
  lock(state)
    更新 context 快照
    panic? → closed = true
    active = None
    还有未送达的插话 → emit(SteeringDropped)（TUI 把它们放回输入框）
    emit(Completed / Cancelled / Failed)
    closed? → emit(Closed)
})
```

几个细节：

- **先占位再执行**：`active` 在 `spawn` 之前就设置好，所以两次几乎同时的 `submit` 只会有一个成功。
- `progress` 回调就是 `|event| { lock(state); emit(Progress{event}) }`，Agent 内部的每个 `ProgressEvent` 都经过这里被编号、写入快照、广播。
- **panic 隔离**：自定义 provider 或工具 panic 时，`catch_unwind` 接住它，Runtime 标记为关闭并发出 `Failed` + `Closed`。否则 `active` 永远不会被清除，Runtime 会永远“忙”。测试：`provider_panic_does_not_leave_runtime_busy_forever`。

| 方案 | 取舍 |
|---|---|
| 忙时拒绝（采用） | 语义清晰；运行中输入的内容走插话（steer）通道 |
| 排队执行 | 用户难以理解排队消息和当前对话的关系；取消一个任务时队列怎么办？ |
| 允许并发任务 | 同一份对话不可能被两个任务同时追加 |

### 3.3 事件（broadcast）与快照（watch）为什么并存

`Inner::emit` 每次都**同时**做两件事：更新快照并 `send_replace` 到 watch，再把带序号的事件 `send` 到 broadcast。

| | broadcast 事件 | watch 快照 |
|---|---|---|
| 内容 | 增量：一段文本、一个工具开始… | 全量当前状态：status、phase、run_id、pending_approval、权限、模型、上下文占用、最后结果/错误 |
| 历史 | 保留最近 256 条，慢消费者会 `Lagged` | 只保留最新值，永不丢 |
| 用途 | 画流式输出、工具列表 | 状态栏；错过事件后的恢复；判断“现在有没有审批在等” |

为什么不只用一个？

- 只有事件：消费者一旦落后，就不知道当前是否在等审批、任务是否已结束，界面会卡死。
- 只有快照：流式文本是“增量”，快照里不可能存所有中间片段；而且多次状态变化之间的过程会丢失。

**慢消费者不阻塞执行**：`broadcast::send` 从不等待接收方；没有订阅者（`run` 模式只等结果）也是合法的，返回的错误被忽略。

**恢复流程**（TUI `run_configurable` 中 `RecvError::Lagged` 分支、`serve` 中发送 `{"type":"snapshot","reason":"lagged"}`）：读快照 → 丢弃半截流式文本 → 把 `last_sequence` 设成快照的 `sequence` → 之后序号 ≤ 它的事件全部忽略（`View::event` 第一行）。测试：`ignores_old_events_after_snapshot_recovery`（TUI）。

### 3.4 `sequence` 和 `run_id`

- `sequence`：Runtime 内全局递增，每个事件一个。前端用它去重和判断新旧。
- `run_id`：每个任务一个。`cancel(run_id)`、`approve(run_id, approval_id, ..)`、`steer(run_id, ..)` 都要求 `run_id` 等于当前任务，否则返回 `false` 或报错。

场景：用户看到任务 3 在跑，按下 Esc；就在这一刻任务 3 结束、用户又通过另一个前端启动了任务 4。不带 `run_id` 的取消会误杀任务 4。测试：`busy_submission_and_stale_cancel_are_rejected_and_shutdown_cleans_up`。

### 3.5 取消、句柄释放与关闭

令牌层级：`ClientLifetime` 持有根令牌，每个任务拿 `child_token()`。

- `cancel(run_id)`：只取消该任务的子令牌。
- **最后一个 `RuntimeHandle` 被 drop**：`ClientLifetime::drop` 取消根令牌，子令牌随之取消。前端崩溃或忘记调用 `shutdown` 时，正在执行的命令也会被清理。注意 `subscribe()` 得到的事件接收端**不**持有句柄，所以“只剩一个事件接收者”时仍会取消。测试：`last_client_drop_cancels_run_even_when_event_receiver_remains`。
- `shutdown().await`：标记 `closed`（拒绝新任务）→ 取消当前任务 → **等待**快照状态变成 `Closed` → 关闭 MCP 服务器子进程。需要确定性清理的宿主（TUI 退出、`serve` 收到 EOF）都会调用它。

### 3.6 只能在空闲时做的操作

`switch_model`、`new_session`、`resume_session`、`reload_project`、`undo_file`、`revoke_permissions` 都要求 `try_lock` 成功**并且** `active.is_none()`。两个条件都检查是因为 `start()` 设置 `active` 和后台任务拿到 `agent` 锁之间有一个小窗口。

`switch_model` 还有一个“先保存再提交”的细节（`Agent::switch_model`）：在会话的**副本**上修改 provider/model、清空 `extra`，保存成功后才替换真正的 provider 和 session。保存失败时 Runtime 保持原样。测试：`failed_session_save_does_not_commit_model_replacement`。

## 4. 可序列化的命令：`RuntimeCommand` / `RuntimeReply`

位置：`crates/mako-runtime/src/events.rs`

所有前端操作都有对应的枚举变体（`Submit`、`Continue`、`Steer`、`Cancel`、`Approve`、`Snapshot`、`Context`、`History`、`Project`、`ReloadProject`、`NewSession`、`RevokePermissions`、`Shutdown`），`RuntimeHandle::dispatch` 把它们分派到对应方法。

- `#[serde(tag = "type", rename_all = "snake_case")]`：JSON 形如 `{"type":"cancel","run_id":3}`，对 Go/TypeScript 客户端友好。
- `deny_unknown_fields`：多一个字段就报错，协议演进时旧服务端不会静默忽略新客户端的意图。测试：`protocol_rejects_unknown_commands_and_extra_fields`。
- 事件同理：`RuntimeEvent`（任务级：Started/Completed/Failed/Cancelled/Closed/Notice/SessionReset/ModelChanged）包着 `ProgressEvent`（步骤级）。

这层抽象让“进程内调用”和“跨进程调用”共用同一份语义：TUI 直接调方法，`serve` 调 `dispatch`，行为完全一致。

## 5. `serve`：JSONL 子进程协议

位置：`apps/mako/src/bridge.rs`

```mermaid
sequenceDiagram
    participant GUI as 父进程（GUI）
    participant S as mako serve
    S->>GUI: {"type":"ready","protocol_version":1,"snapshot":{...}}
    GUI->>S: {"id":"r1","command":{"type":"submit","prompt":"..."}}
    S->>GUI: {"type":"response","id":"r1","ok":true,"result":{"type":"started","run_id":1}}
    S-->>GUI: {"type":"event","event":{"sequence":2,"run_id":1,"event":{...}}}
    Note over S,GUI: 事件持续推送；落后时推 {"type":"snapshot","reason":"lagged"}
    GUI->>S: EOF 或 shutdown
    S->>S: runtime.shutdown()，再把剩余事件刷出
```

设计选择：

| 决策 | 原因 | 放弃的方案 |
|---|---|---|
| stdin/stdout 子进程，而不是监听端口 | 没有端口就没有“谁能连接”的认证问题；父进程独占管道就是天然的访问控制；进程生命周期跟随父进程 | HTTP/WebSocket：需要认证、端口冲突、防 DNS rebinding |
| 一行一个 JSON（JSONL） | 任何语言都能逐行读；不需要长度前缀或分帧库 | gRPC/protobuf：引入代码生成和依赖，对本机通信过重 |
| 请求带 `id`，响应回显 | 客户端可以并发发请求并配对响应 | — |
| stdout 只写协议，诊断走 stderr | 一行日志混进 stdout 就会破坏客户端解析 | — |
| 单行最长 1 000 000 字节（`LinesCodec::new_with_max_length`） | 防止恶意或错误客户端发送无限长的行耗尽内存；超长视为协议错误并结束连接 | 不限制 |
| 格式错误的请求只回错误，连接继续 | 一个 bug 不应杀死整个会话 | — |
| EOF 视为关闭 | 父进程崩溃时子进程自动清理 | 等待显式 shutdown：父进程崩溃会留下孤儿 |

`--ask-permissions` 时使用 `RuntimeHandle::new_interactive`，客户端必须对 `approval_requested` 事件回 `approve` 命令。测试：`jsonl_interactive_approval_gates_write_and_rejects_stale_replies`。

## 6. 非交互前端：`run` 与 `chat`

`apps/mako/src/main.rs` 的 `run_once_with_images`：订阅事件 → `submit` → 循环读事件，工具开始/失败/待办打到 stderr，遇到终止事件返回；`Lagged` 时读快照判断是否已经结束。`run` 模式默认使用 `RuntimeHandle::new`（无审批，权限由 `--allow-*` 决定），`--json` 输出结构化结果。退出码：成功 0、失败 1、取消 130（与 shell 约定一致）、到达轮数上限视为失败。

## 7. 边界与已知限制

- 快照不是完整历史：不包含聊天记录，历史要用 `History` 命令（任务运行时不可用）。
- 事件缓冲固定 256 条。
- `serve` 一个进程一个 Runtime 一个会话；多会话需要多个子进程。
- 协议没有认证，安全性完全依赖“父进程私有管道”这一前提。

## 8. 测试

- `crates/mako-runtime/tests/runtime.rs`：`serializable_commands_deliver_ordered_events_to_multiple_frontends`、`busy_submission_and_stale_cancel_are_rejected_and_shutdown_cleans_up`、`last_client_drop_cancels_run_even_when_event_receiver_remains`、`provider_panic_does_not_leave_runtime_busy_forever`、`model_switch_cannot_mutate_a_busy_runtime`
- `apps/mako/tests/protocol.rs`：`jsonl_sidecar_supports_submit_events_invalid_requests_snapshot_and_shutdown`、`jsonl_cancel_stops_shell_descendants_and_leaves_session_valid`、`real_cli_runs_against_mock_and_outputs_machine_readable_result`

## 9. 延伸阅读

- [Agent 主循环](../../agent-loop/04-engineering/technical-design.md)
- [交互审批](../../interactive-approvals/04-engineering/technical-design.md)
- [运行中插话](../../mid-run-steering/04-engineering/technical-design.md)
- [TUI 架构与交互](../../tui-architecture/04-engineering/technical-design.md)
- [runtime-protocol.md](../../runtime-protocol.md)：协议使用手册
