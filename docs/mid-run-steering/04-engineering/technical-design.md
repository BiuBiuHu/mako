# 运行中插话（任务进行中追加消息）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-11 | 初版：插话队列、步骤边界注入、`steer` 协议命令、TUI 运行中 Enter 发送 |
| v1.0 | 2026-12-24 | 补充时序、关键代码路径与测试对照 |

## 1. 结论

任务执行期间，用户可以继续输入并发送消息（“插话”）。这些消息先进入队列，Agent 在下一个**步骤边界**把它们作为用户消息加入对话，模型在下一次调用时就能看到。这样不需要取消任务，也不会丢失已经完成的进度。对标 Claude Code 运行中输入的行为。

- TUI：任务运行中按 Enter，不再提示“任务结束后发送”，而是直接插话。
- 协议：新增 `steer { run_id, prompt }` 命令，以及 `steering_queued`、`steering_delivered` 两个事件。
- 送达时机：每次调用模型之前。如果模型已经给出最终回答而队列里还有消息，本次任务不结束，继续一轮来回应这些消息。

## 2. 背景与问题

现在任务一旦开始，用户只有两个选择：等它跑完，或者 Ctrl+C 取消。

- 发现模型方向跑偏（例如改错了文件、用错了库），只能取消后重新描述，已经完成的调研全部浪费。
- 想补充一个刚想起来的要求（例如“顺便把测试也加上”），只能等任务结束后再提，模型可能已经按旧理解做完了。
- 长任务（几十轮工具调用）中，这个问题尤其明显。

## 3. 目标与非目标

**目标**

1. 运行中可以随时发送补充消息，不中断当前任务。
2. 不破坏会话结构：工具调用和工具结果的配对规则始终成立，会话随时可以保存和恢复。
3. 消息不会悄悄丢失：没送达的消息要明确告诉用户。
4. 所有宿主（TUI、`serve` JSONL）都能用。

**非目标**

- 打断正在进行的模型调用或工具执行：那就是取消，已有 Ctrl+C。
- 插话改变权限：插话只是普通的用户消息，权限仍然只能通过审批改变。
- 子代理运行期间直接把消息送给子代理：子代理是一次性的短任务，消息在子代理结束后送给主代理。

## 4. 关键决策与理由

### 4.1 在步骤边界注入，而不是立即插入

| 方案 | 问题 |
|---|---|
| A. 收到就立即追加到会话 | 如果此时模型刚返回了工具调用、工具结果还没写入，插入的用户消息会夹在工具调用和结果之间。OpenAI 兼容接口会拒绝这种请求，会话校验也通不过 |
| B. 取消当前步骤，带着新消息重来 | 会浪费已经执行到一半的工具调用，而且部分工具（写文件、命令）的副作用无法回滚 |
| **C. 放入队列，在下一次调用模型之前注入（选用）** | 最多延迟一个步骤（一次模型调用或一批工具），但会话结构始终合法 |

注入点在步骤循环的开头。此时上一批工具结果已经全部写入，最后一条消息要么是用户消息，要么是工具结果，后面再加用户消息完全合法。

### 4.2 模型给出最终回答时，队列不空就继续

用户可能在最后一次模型调用期间发出插话。如果此时直接结束任务，插话就没有被回应。所以：模型返回最终回答（或计划模式下提交计划）时，如果队列里还有消息，就把回答写入会话，然后继续下一轮，让模型回应插话。这一轮仍然受 `max_steps` 限制。

### 4.3 队列由 Agent 持有，RuntimeHandle 共享同一个队列

任务运行期间 Agent 被执行任务占用（被锁住），宿主无法直接访问。所以队列是一个共享的 `Arc<Mutex<VecDeque<String>>>`：Agent 构造时创建，RuntimeHandle 持有它的一个副本。往里放消息不需要等 Agent 的锁，因此即使 Agent 正在等模型返回，插话也能立即入队。

### 4.4 用 run_id 防止送错任务

`steer` 必须带上当前任务的 `run_id`，与 `cancel`、`approve` 的做法一致。这样如果宿主的界面状态落后（任务已经结束、新任务已经开始），旧的插话不会被送进新任务。

### 4.5 未送达的消息要告诉用户

任务可能在插话入队后被取消、失败，或者恰好在最后一次检查队列之后才收到插话。任务结束时，RuntimeHandle 会取出队列中剩下的消息，发出 `steering_dropped` 事件，并附上原文。TUI 会把这些内容放回输入框，用户不需要重新输入。每个新任务开始时也会清空队列。

### 4.6 注入的消息带简短说明

注入的用户消息前面会加一行英文说明，告诉模型这是任务进行中收到的补充，应当结合当前进度继续，而不是从头开始。如果不加这一行，部分模型会把它当成一个全新的任务，丢下手上做到一半的工作。

### 4.7 限制

- 每个任务最多排队 8 条，每条最多 16 KiB，防止误操作（例如粘贴了大量内容并反复回车）把上下文撑满。
- 子代理不读取队列，插话在子代理结束后由主代理接收。

## 5. 详细设计

### 5.1 Agent

- 新增字段 `steering: Steering`（`Arc<Mutex<VecDeque<String>>>`），并提供 `steering_queue()` 供 RuntimeHandle 获取。
- 新增方法 `deliver_steering(emit) -> bool`：取出队列中的全部消息，逐条作为用户消息写入会话，并发出 `SteeringDelivered { text }`。
- 步骤循环开头调用 `deliver_steering`。最终回答或提交计划时，如果队列不为空，就把回答写入会话并 `continue`。

### 5.2 RuntimeHandle

- `steer(run_id, prompt)`：检查任务确实在运行、`run_id` 匹配、没有超过条数和长度上限，然后入队，并发出 `Progress(SteeringQueued { text })`。
- `submit` 开始新任务时清空队列。任务结束时，把剩余消息以 `Progress(SteeringDropped { texts })` 事件发出。

### 5.3 协议

- 命令：`{"type":"steer","run_id":N,"prompt":"..."}`，返回 `{"type":"steering_queued"}`。
- 事件：`progress/steering_queued {text}`、`progress/steering_delivered {text}`、`progress/steering_dropped {texts}`。
- 以上都是新增内容，`protocol_version` 仍为 1，旧宿主会忽略不认识的事件。

### 5.4 TUI

- 运行中按 Enter：以 `/` 开头的内容仍按本地命令处理，其他内容通过 `steer` 发送，输入框清空，并记入历史。
- `steering_delivered` 时，在对话区显示“你（插话）”和消息原文。
- `steering_dropped` 时，提示“以下插话未送达，已放回输入框”，并把原文放回输入框。
- 输入框标题从“任务结束后按 Enter 发送”改为“Enter 插话（下一步送达）”。

## 6. 风险与应对

| 风险 | 应对 |
|---|---|
| 插话和最终回答之间存在竞态 | 最终回答前检查队列；任务结束时再兜底取出剩余消息，作为“未送达”交还用户 |
| 模型把插话当成新任务 | 注入时附带说明行 |
| 宿主状态过期，插话送进了别的任务 | 必须带 `run_id`，不匹配时拒绝 |
| 插话过多撑满上下文 | 每个任务最多 8 条、每条最多 16 KiB；自动压缩仍然生效 |

## 7. 关键代码路径

### 7.1 数据结构

```rust
// crates/mako-runtime/src/agent/steering.rs
type Steering = Arc<Mutex<VecDeque<String>>>;
const MAX_QUEUED: usize = 8;
const MAX_STEER_BYTES: usize = 16 * 1024;
```

`Agent` 和 `RuntimeHandle` 各持有一份 `Arc`，指向同一个队列。这是整个设计的核心：任务运行时 `Agent` 被独占，界面拿不到它的锁，但可以只锁住这个很小的队列。

### 7.2 时序

```mermaid
sequenceDiagram
  participant U as 用户
  participant H as RuntimeHandle::steer
  participant Q as 队列
  participant L as model_loop
  L->>L: 第 N 轮：正在执行工具
  U->>H: 输入文字，Enter
  H->>H: 检查长度、run_id、任务是否在运行
  H->>Q: push_back
  H-->>U: SteeringQueued 事件
  L->>L: 第 N 轮的工具全部执行完，结果写入对话
  L->>Q: 第 N+1 轮开头 deliver_steering()：drain
  L->>L: 追加为 user 消息，前面带说明
  L-->>U: SteeringDelivered 事件
  L->>L: 请求模型，此时能看到新消息
```

### 7.3 关键函数

| 函数 | 位置 | 要点 |
|---|---|---|
| `RuntimeHandle::steer` | `control.rs` | 持有 `state` 锁时检查 `run_id`，再入队。两步在同一把锁内完成，任务不会在检查之后、入队之前结束 |
| `deliver_steering` | `agent/steering.rs` | 只在每轮开头调用，此时对话以用户消息或完整的工具结果结尾，插入不会破坏配对 |
| `has_steering` | 同上 | 模型给出最终回答时检查，不为空就再来一轮，而不是结束任务 |
| 任务收尾 | `control.rs` | `drain` 剩余消息，通过 `SteeringDropped` 还给用户 |

锁的顺序固定为先 `state` 后 `steering`；`Agent` 一侧只取 `steering`，不会形成死锁。持锁期间没有 `.await`，所以用标准库的 `Mutex` 即可。

## 8. 测试

测试名就是需求清单，可以对照源码阅读：

| 测试 | 覆盖 |
|---|---|
| `steering_during_a_tool_step_arrives_after_the_tool_results` | 位置正确，会话仍然合法 |
| `steering_during_the_final_answer_extends_the_run` | 最后一刻的插话不会丢 |
| `steering_is_validated` | 空内容、过长、错误的 `run_id`、超过 8 条 |
| `undelivered_steering_is_returned_and_never_leaks_into_the_next_run` | 没送达的交还，不混进下一个任务 |
| `steering_while_planning_revises_the_plan` | 计划模式下继续修改计划 |

**覆盖要点**

- 在工具执行期间插话：下一次模型请求包含该消息，并且位于工具结果之后；会话校验通过。
- 在最后一次模型调用期间插话：任务不结束，多一轮来回应；结果是第二次回答。
- `run_id` 不匹配、没有任务在运行、超过上限：都会被拒绝。
- 任务被取消时，队列中的消息通过 `steering_dropped` 交还；下一个任务不会收到这些旧消息。
- 计划模式下提交计划时如果有插话：继续下一轮，而不是结束。
- 协议：`steer` 命令通过 `serve` 可用。
- TUI PTY 验收：运行中输入并回车，消息在下一步送达，模型请求中包含该消息。
