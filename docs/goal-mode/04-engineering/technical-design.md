# 目标模式（/goal）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.2 | 2026-12-13 | 新增第 6 节“实现详解（代码走读）”：时序、核心循环、并发与锁、事件、持久化、TUI、CLI、token 计量、边界情况、扩展点 |
| v0.1 | 2026-12-13 | 初版：`/goal` 设置/查看/暂停/恢复/清除，`update_goal` 工具，自动续跑循环，轮数与 token 预算，空转检测，会话持久化，`mako run --goal` |

## 1. 结论

新增“目标模式”：用户用一句话给出**最终要达到的状态**，Mako 不再每轮停下来等用户说“继续”，而是自己一轮接一轮地干，直到：

- 模型用证据确认目标已达成，调用 `update_goal(status="complete")`；
- 模型确认卡在必须由人解决的问题上，调用 `update_goal(status="blocked")`；
- 轮数或 token 预算用完（系统强制，最后让模型做一次不带工具的收尾总结）；
- 某一轮完全没有调用工具（判定为空转，自动暂停）；
- 用户按 Esc 中断，或输入 `/goal pause`（本轮结束后暂停）。

命令：

| 命令 | 作用 |
|---|---|
| `/goal [--turns N] [--tokens N] 目标描述` | 设置目标并立即开始（已有目标时替换） |
| `/goal` | 查看目标、状态、已跑轮数、token、用时、最近说明 |
| `/goal pause` | 运行中也可用：当前这一轮结束后暂停 |
| `/goal resume [--turns N] [--tokens N]` | 恢复已暂停/受阻/预算用尽的目标，可同时调整预算 |
| `/goal clear` | 清除目标（别名 stop / off / cancel） |

无界面场景：`mako run --goal "目标" [--goal-turns N] [--goal-tokens N]`，JSONL 协议新增类型化命令 `{"type":"goal","action":{...}}`。

## 2. 背景与问题

现在 Mako 的一次任务 = 一次用户消息驱动的模型循环。模型自己觉得“差不多了”就会回一段文字结束；遇到大任务（迁移一个模块、把所有测试修绿、按设计文档实现完整功能），用户只能反复输入“继续”，而且模型经常在没做完时宣称完成。

已有的“达到 max_steps 后暂停、按 Enter 继续”只解决了**单轮步数上限**，解决不了“模型主动提前收工”和“需要人一直盯着”。

## 3. 调研：同类产品怎么做

| | Codex CLI `/goal`（0.128+） | Claude Code `/goal` |
|---|---|---|
| 谁判断完成 | 干活的模型自己，通过 `update_goal(status=complete)` 工具声明；续跑提示词要求逐条“完成审计” | 每轮结束后由**另一个小模型**（evaluator）读对话判定 met / not met / impossible |
| 续跑触发 | 线程空闲 + 目标 active + 预算未尽 → 注入 `continuation.md` 提示词开始新一轮 | Stop hook：evaluator 判 not met 就继续 |
| 状态 | active / paused / complete / blocked / budget_limited | 设置 / 清除（达成或不可能时自动清除） |
| 预算 | 可选 token 预算；到达后注入 `budget_limit.md`，让模型收尾而不是硬杀 | 没有专门预算，建议在条件里写“或 20 轮后停止” |
| 防空转 | 续跑轮没有任何工具调用，就不再自动续跑 | 连续几轮没有工具调用就停，目标保留 |
| 受阻 | `blocked` 只能在同一阻塞连续出现 3 轮后使用 | evaluator 判 impossible |
| 暂停权限 | 模型**不能**自己暂停/恢复/改预算，只能 complete / blocked（以及用户明确要求时 paused） | — |
| 持久化 | 线程状态，恢复线程时恢复 | 恢复会话时恢复（轮数和计时清零） |

参考：Codex 源码 `codex-rs/ext/goal`（`templates/goals/continuation.md`、`budget_limit.md`、`tools/src/goal_spec.rs`），Claude Code 文档 code.claude.com/docs/en/goal。

## 4. 关键决策与理由

### 4.1 完成由干活的模型用工具声明，不另起评审模型

| 方案 | 优点 | 缺点 |
|---|---|---|
| A. 从模型回答文字里猜“完成了没有” | 无需新工具 | 不可靠，国产模型输出格式差异大 |
| B. 每轮结束后调用独立评审模型（Claude Code 做法） | 不让“运动员当裁判” | 每轮多一次模型调用；Mako 只配置了一个模型，没有可靠的“小快模型”；评审模型看不到文件，只能读对话，信息并不比干活的模型多 |
| **C. 模型通过 `update_goal` 工具声明，配合强约束提示词和系统硬限制（Codex 做法，选用）** | 零额外调用；声明是结构化的，不靠解析文字；要求附带证据摘要 | 模型可能过早宣称完成 |

C 的风险用三层兜底：续跑提示词里要求逐条“完成审计”（来自 Codex 的经验，要求用文件、命令输出、测试结果证明每条要求）；`update_goal` 必须附 `summary`（证据摘要），会显示给用户；用户随时可以 `/goal resume` 让它接着干。B 作为后续可选项保留（见 §9）。

### 4.2 续跑循环放在 Runtime/Agent 里，不放在 TUI

| 方案 | 问题 |
|---|---|
| TUI 在收到 Completed 后自动再提交一次 | `mako run`、`serve`（MyGo GUI）、`chat` 都要各写一遍；每轮是一个独立 run，Esc 只能取消当前轮，插话会被当成新任务 |
| **Agent 内部循环，一个目标 = 一个 run（选用）** | 所有宿主自动获得同样行为；Esc 取消整个目标运行；运行中插话照常在下一步送达 |

一个目标运行内部的结构：

```
run_goal
 ├─ 第 1 轮：追加“目标开始”用户消息 → model_loop（最多 max_steps 次模型调用）
 ├─ 检查：模型已 complete/blocked？ 用户请求暂停？ 本轮无工具调用？ 预算用尽？
 ├─ 第 2 轮：追加“目标续跑”用户消息（含轮数、token、完成审计要求）→ model_loop
 └─ …直到满足停止条件
```

每一“轮”就是现有的 `model_loop`，所以上下文自动压缩、审批、插话、`max_steps` 单轮上限都原样复用。单轮达到 `max_steps` 时，在目标模式下不算失败，直接进入下一轮（这正是目标模式要解决的事），但计入轮数。

### 4.3 状态机

```
            /goal 目标
                │
                ▼
   ┌────────► active ──── update_goal(complete) ───► complete
   │            │  ├────── update_goal(blocked) ────► blocked ──┐
   │            │  ├────── 轮数/token 用尽 ─────────► budget_limited ─┤
   │            │  └── Esc / /goal pause / 空转 / 出错 / 会话恢复 ─► paused ─┤
   │            │                                                           │
   └──────────── /goal resume ◄─────────────────────────────────────────────┘
```

- 不变量：**`active` 只在目标运行进行中出现**。会话文件里如果存着 `active`（进程被杀、崩溃），加载时改为 `paused`，说明“会话恢复”，不会一打开就自己跑起来。
- 模型只能把目标改成 `complete` 或 `blocked`。暂停、恢复、改预算、清除都只能由用户做（与 Codex 一致：模型不能自己给自己放假，也不能给自己加预算）。
- `complete` 后不能 resume（目标已达成），要做新目标就 `/goal 新目标`。

### 4.4 预算：轮数必有、token 可选，到点让模型收尾

- **轮数上限**默认 20，`--turns` 可设 1..=200。每次 `/goal resume` 重新计算本次运行的轮数（累计轮数另记）。理由：轮数是用户最容易理解的“别跑太久”，并且有它在，无论模型怎么表现都一定会停。
- **token 预算**可选（`--tokens`），按厂商返回的 `usage.total_tokens` 累计（没有则用 prompt+completion）。token 预算是累计的，恢复时如果已经用尽，必须用 `--tokens` 提高，否则拒绝恢复。
- 预算用尽时不直接硬停，而是追加一条“预算已用尽”消息，**不提供任何工具**再调用一次模型，让它总结已完成的、剩余的和下一步建议，然后状态置为 `budget_limited`。不给工具保证这次收尾调用不会再改文件。这借鉴了 Codex 的 `budget_limit.md`。
- 为了让不带工具的请求在所有 OpenAI 兼容厂商上合法，`request_body` 在工具列表为空时不再发送 `tools` 和 `tool_choice`（部分厂商对“tool_choice 但无 tools”返回 400）。

### 4.5 空转检测：一轮没有任何工具调用就暂停

模型在目标模式下“只说不做”（复述计划、问用户问题、反复说“我将要……”）是最常见的浪费。规则：某一轮结束时目标仍是 `active`，且这一轮没有发生任何工具调用，就把目标置为 `paused`，说明“本轮没有任何操作，可能在等待你的输入”。

- 这比 Codex（续跑轮无工具调用则不再续跑）略严：第一轮也适用。第一轮就不调用工具，几乎总是模型在向用户提问，此时应该停下来让用户回答。
- 用户回答后，用 `/goal resume` 接着跑；如果只是普通聊天，目标保持暂停，不会被普通消息意外拉起。

### 4.6 目标文本进 system 提示，续跑提示进对话

- 目标描述、当前状态和完成规则附加在每次重建的 system 提示中（和待办清单一样），保证上下文压缩、会话恢复后模型仍看得到完整目标。目标描述明确标注为“用户提供的数据”。
- 续跑提示作为一条 `user` 消息追加，以固定标记 `[Mako goal continuation]` 开头（Mako 的会话只允许第 0 条是 system）。`/history` 和导出把这类消息显示为 `goal` 角色，而不是“你”。
- 续跑提示只写当轮信息（第几轮/上限、token、完成审计要求、防空转要求），保持短小，避免每轮重复占用上下文。

### 4.7 用类型化命令，而不是把 `/goal` 字符串塞给模型循环解析

交互复盘（docs/interaction-redesign）指出的根因是：斜杠命令以字符串形式穿过三层分别解析。目标模式不再走这条路：

- Runtime 新增 `RuntimeHandle::{set_goal, resume_goal, pause_goal, clear_goal, goal}` 和 JSONL 命令 `RuntimeCommand::Goal { action }`。
- `/goal` 文本只在宿主（TUI、chat）里解析一次，解析函数 `parse_goal_command` 放在 mako-runtime 中供各宿主共用，保证语法一致。
- `run_inner` 不认识 `/goal`；如果有人把 `/goal ...` 作为普通任务提交，按普通文本处理。

### 4.8 运行中允许的操作

| 操作 | 运行中 | 理由 |
|---|---|---|
| `/goal`（查看） | 允许 | 只读，读 snapshot |
| `/goal pause` | 允许 | 设置共享标志，**当前轮结束后**暂停，不打断正在写的文件 |
| Esc | 允许 | 立即取消当前模型调用/工具，目标置为 `paused` |
| 插话 | 允许 | 与普通任务相同，下一步送达 |
| `/goal 新目标`、`resume`、`clear` | 拒绝 | 需要独占 Agent，提示先 Esc 或 `/goal pause` |

### 4.9 与其他模式的关系

- 计划模式下不能设置目标（先 `/plan off`）：计划模式要求“出计划后停下等批准”，和“自主持续推进”冲突。
- 子代理不提供 `update_goal`，目标只属于主代理。
- `/new` 清除目标；`/resume` 加载会话时恢复目标（`active` → `paused`）。
- 普通消息、`/retry` 不会自动拉起暂停中的目标。

## 5. 数据结构

```rust
// Session（会话文件，可选字段，旧会话无需迁移，version 仍为 1）
pub goal: Option<Goal>,

pub struct Goal {
    pub objective: String,          // 1..=4000 字符
    pub status: GoalStatus,         // active | paused | complete | blocked | budget_limited
    pub turns: u32,                 // 本次运行已跑轮数
    pub total_turns: u32,           // 累计轮数
    pub max_turns: u32,             // 本次运行轮数上限
    pub tokens_used: u64,           // 累计 token
    pub token_budget: Option<u64>,  // 可选累计 token 预算
    pub elapsed_secs: u64,          // 累计用时
    pub note: Option<String>,       // 最近一次状态变化的原因 / 模型的证据摘要
}
```

事件：`ProgressEvent::GoalUpdated { goal: Option<Goal> }`；`ProgressEvent::GoalTurnFinished { turn, text }` 在某轮结束且目标继续时发出（非流式厂商不会产生文本增量，宿主用它显示中间轮的回答）；`RuntimeSnapshot.goal` 随之更新，TUI 状态栏显示“目标 3/20 轮”。`RunResult.goal` 携带运行结束时的目标，供 `mako run --json` 和 serve 客户端使用。

`update_goal` 工具：

```json
{"name":"update_goal","parameters":{"status":"complete | blocked","summary":"证据或阻塞原因，1..=2000 字符"}}
```

只有目标处于 `active` 时才提供；无需审批（只改 Agent 自身状态）。

## 6. 实现详解（代码走读）

这一节按“从用户敲下 `/goal` 到屏幕出现‘目标已完成’”的顺序，把每段代码做了什么、为什么这样写讲清楚。行号以本 PR 提交时为准，代码移动后以函数名为准。

### 6.1 模块地图

| 文件 | 负责什么 |
|---|---|
| `crates/mako-runtime/src/session.rs` | `Goal` / `GoalStatus` 数据结构，随会话文件持久化 |
| `crates/mako-runtime/src/agent/goal.rs` | 目标模式的全部核心逻辑：命令解析、状态机、续跑循环、`update_goal` 工具、提示词 |
| `crates/mako-runtime/src/agent.rs` | 在通用工具循环 `model_loop` 中接入 `update_goal`、工具调用计数、收尾阶段禁用工具；会话恢复时修正状态 |
| `crates/mako-runtime/src/agent/extensions.rs` | `refresh_system` 把目标写进 system 提示；`/new` 清除目标 |
| `crates/mako-runtime/src/control.rs` | `RuntimeHandle` 对外的类型化 API（set/resume/pause/clear），把目标运行作为一种 `Job` 交给后台任务 |
| `crates/mako-runtime/src/events.rs` | 事件 `GoalUpdated` / `GoalTurnFinished`、快照字段 `goal`、协议命令 `RuntimeCommand::Goal` |
| `crates/mako-tui/src/commands.rs` | `/goal` 文本命令 → 调 `RuntimeHandle`；状态弹窗文字 |
| `crates/mako-tui/src/lib.rs` | 事件渲染（续跑分隔线、完成说明）、状态栏徽标 |
| `apps/mako/src/main.rs` | `mako run --goal`、`chat` 里的 `/goal`、退出码 |
| `crates/mako-sdk/src/provider.rs` | 工具列表为空时不发送 `tools` / `tool_choice` |

分层原则和现有代码一致：**SDK 只管和模型说话，Runtime 管状态和循环，TUI/CLI 只是宿主**。目标模式的所有“规则”都在 Runtime，宿主只负责把用户意图变成类型化调用、把事件画出来。

### 6.2 一次目标运行的完整时序

```
用户输入 "/goal 让测试全部通过"
  │
  ▼ TUI 主循环（lib.rs，Enter 分支）：以 / 开头 → commands::execute
  ▼ commands.rs goal_command()
  │    parse_goal_command("让测试全部通过") → GoalAction::Set{objective, limits}
  ▼ RuntimeHandle::set_goal()                         control.rs
  │    idle_agent()：try_lock 拿到 Agent，确认没有任务在跑
  │    Agent::set_goal()：校验 → session.goal = Some(Goal{status: Active, ...})
  │    start_goal()：发 GoalUpdated（turns=0）→ 释放 Agent 锁 → start(Job::Goal{fresh:true})
  ▼ start()：分配 run_id，状态置 Running，发 Started{"/goal 让测试全部通过"}，tokio::spawn 后台任务
  ▼ 后台任务：agent.lock().await → Agent::run_goal(fresh=true)        goal.rs
       goal_loop：
         追加 “[Mako goal start] …<objective>…” 用户消息
         loop {
           turns += 1，发 GoalUpdated（TUI 状态栏变成“目标 1/20 轮”）
           model_loop(...)   ← 和普通任务完全相同的工具循环（审批、压缩、插话都在这里）
           absorb_turn：累计 token / 步数 / 最后一段回答
           检查停止条件（见 6.3）
           发 GoalTurnFinished{turn, text}
           追加 “[Mako goal continuation] Turn 2/20 …” 用户消息
         }
       run_goal 收尾：累计用时、异常时改为 Paused、刷新 system 提示、写盘、发最终 GoalUpdated
  ▼ start() 的后台任务收到 Ok(RunResult{goal: Some(..)}) → 发 Completed
  ▼ TUI：Completed 渲染最后回答，再追加“目标已完成（4 轮 · … token · … 秒）+ 证据摘要”
```

### 6.3 核心循环：`Agent::run_goal` / `goal_loop`（goal.rs:306、341）

`run_goal` 是外壳，`goal_loop` 是真正的循环。拆成两层是为了让**无论循环以何种方式结束**（正常、出错、取消），收尾逻辑都只写一遍：

```rust
let outcome = self.goal_loop(fresh, cancellation, emit).await; // 可能是 Err(Cancelled)
self.tools_disabled = false;                 // 防止收尾阶段中途出错后标志残留
goal.elapsed_secs += ...;
if goal.status == Active { goal.status = Paused; goal.note = 原因 }  // 维持不变量
let _ = self.refresh_system();               // 停止后 system 提示不再写“ACTIVE GOAL”
let saved = self.checkpoint();               // 无论成败都写盘
self.emit_goal(emit);
let mut result = outcome?;                   // 先写盘、发事件，再把错误往上抛
```

注意 `outcome?` 放在写盘之后：如果先 `?`，取消时会直接返回，会话文件里就留下 `active`，违反“active 只在运行中出现”的不变量。

`goal_loop` 每一轮之后按固定顺序检查停止条件，顺序本身有含义：

| 顺序 | 条件 | 结果 | 为什么排在这里 |
|---|---|---|---|
| 1 | `goal.status != Active` | 退出 | 模型已在本轮调用 `update_goal`；完成优先于一切，不应被预算覆盖成“预算用尽” |
| 2 | `goal_pause.swap(false)` 为真 | Paused | 用户明确要求暂停，比自动判断优先 |
| 3 | `self.tool_calls == calls_before` | Paused | 本轮零工具调用 = 空转/提问；此时不该再消耗预算做收尾总结 |
| 4 | 轮数或 token 超限 | BudgetLimited + 收尾调用 | 只有“在干活但没干完”才需要收尾总结 |
| 5 | 都不满足 | 追加续跑消息，进入下一轮 | |

**“本轮有没有调用工具”怎么判断**：`Agent` 新增字段 `tool_calls: usize`，在 `model_loop` 处理每个工具调用的入口处 `+1`（agent.rs:530）。`goal_loop` 在每轮开始前记下 `calls_before`，结束后比较。没有用“消息条数差”判断，是因为一轮中途可能发生自动上下文压缩，消息数组会被重写，下标就不可靠了；计数器不受压缩影响。

**为什么单轮 `max_steps` 暂停不算停止**：`model_loop` 达到 `max_steps` 时返回 `paused: true`，普通任务会停下等用户按 Enter。目标模式里这正是要自动处理的情况，所以直接计为一轮、进入下一轮。此时对话以完整的工具结果结尾，后面接一条 user 续跑消息在 OpenAI 协议下是合法的。

**收尾调用**（预算用尽时）：

```rust
self.stop_goal(BudgetLimited, note);   // 先改状态
self.refresh_system()?;                // system 提示去掉 ACTIVE GOAL，update_goal 也不再提供
push("[Mako goal budget] … Do not call tools …")
self.tools_disabled = true;            // 第二道保险
let wrap = self.model_loop(&[], …).await;   // 工具定义为空
self.tools_disabled = false;
```

“不提供工具定义”是第一道保险；但模型可能凭对话历史“幻觉”出一个工具调用，所以 `model_loop` 里还有第二道：`tools_disabled` 为真时，任何工具调用都直接返回 `denied` 错误、不执行（agent.rs:531）。这与计划模式“隐藏 + 执行前拦截”的双保险是同一个思路（见 docs/todos-plan-mode）。

### 6.4 `update_goal` 如何接进通用工具循环（agent.rs:530）

`model_loop` 原本对每个工具调用依次判断：`view_image` → 计划/待办工具 → 普通工具（需要审批的走审批）。新增分支放在**最前面**：

```rust
self.tool_calls += 1;
if self.tools_disabled || (self.depth == 0 && name == goal::GOAL_TOOL) {
    let result = if cancelled { … } else if self.tools_disabled { denied } else { self.update_goal(args, emit) };
    push tool message; emit ToolFinished; continue;
}
```

- 放在最前面：收尾阶段必须拦住**所有**工具，包括 `view_image`、`update_todos`。
- `depth == 0`：子代理（depth=1）不认识这个工具，会落到原有“不在白名单”的拒绝路径。
- 不经过审批：它只改 Agent 自己的内存状态，不碰工作区，和 `update_todos` 一样。
- 每个工具调用都必须写回一条 `tool` 消息，即使被拒绝。否则会话校验 `Session::validate` 会因为“工具调用结果不完整”拒绝保存。

`Agent::update_goal`（goal.rs:248）做三件事：校验参数（`deny_unknown_fields`、summary 1..=2000 字）→ 改状态和 `note` → 立即发 `GoalUpdated`。它**不**结束当前轮：模型拿到“目标已标记为完成，请简要汇报后结束本轮”的工具结果后，通常再输出一段总结文字，这段文字就是 `Completed` 里的最终回答。循环在这一轮结束后看到状态不是 Active，按 6.3 第 1 条退出。

### 6.5 提示词放在哪里、原文是什么

模型在目标模式下看到三类文字：

1. **system 提示尾部**（`goal_prompt`，goal.rs:229；由 `refresh_system` 在 extensions.rs:21 拼接，位于项目指令和待办清单之后）。只在目标 Active 时出现：

   ```
   ACTIVE GOAL (set by the user; persists across turns until achieved):
   <objective>
   {目标原文}
   </objective>
   Goal mode: work autonomously toward this end state; … Call update_goal(status="complete", summary=evidence) only when current evidence … proves every requirement is met. …
   ```
   放在 system 里而不是只放对话里，是因为自动压缩会把早期消息摘要掉，而 system 提示每轮都会重建（与待办清单的处理方式相同）。

2. **第一轮的开始消息**（`START_NOTE` + 目标 + `CONTINUE_NOTE`，goal.rs:114/116），以 `[Mako goal start]` 开头。

3. **之后每轮的续跑消息**（`continuation_text`，goal.rs:456），以 `[Mako goal continuation]` 开头，带“第几轮/上限、已用 token、预算”，后接 `CONTINUE_NOTE`。`CONTINUE_NOTE` 的要点来自 Codex 的 `continuation.md`，精简为五条：看当前真实状态而不是记忆；本轮必须用工具推进，复述计划不算进展；不许把目标缩小成更容易的版本；宣布完成前逐条审计证据，证据不足就继续；完成/受阻用 `update_goal` 报告。

为什么三处都用英文：Mako 现有的系统提示全部是英文，国产模型对英文指令的遵循度更稳定；模型面向用户的输出仍然要求“用用户的语言”。

为什么续跑消息用 `user` 角色：会话校验只允许第 0 条是 `system`（`Session::validate`）。为了在界面上区分，`RuntimeHandle::transcript`（control.rs:187）看到以 `GOAL_MESSAGE_MARK = "[Mako goal"` 开头的 user 消息，就把角色改成 `goal`，TUI 显示为“目标模式（自动）”。

### 6.6 并发：锁、暂停标志和竞态

Runtime 里有两把锁：

- `Inner.agent: tokio::sync::Mutex<Agent>`：**整个 run 期间**被后台任务持有。
- `Inner.state: std::sync::Mutex<State>`：保护快照和 `active` 取消令牌，只短暂持有。

因此运行中**拿不到 Agent**。这决定了各个命令的实现方式：

| 操作 | 实现 | 原因 |
|---|---|---|
| `/goal`（查看） | 读 `snapshot.goal` | 不需要 Agent；快照在每个 `GoalUpdated` 事件时更新（control.rs:41） |
| `/goal pause` | 设置共享的 `Arc<AtomicBool>` | Agent 在后台任务手里；与“插话”共享 `Arc<Mutex<VecDeque>>` 是同一个模式。标志在 `RuntimeHandle::build` 时从 Agent 克隆一份出来（`goal_pause_flag()`） |
| Esc | 已有的 `CancellationToken` | `goal_loop` 中的 `model_loop` 会返回 `Err(Cancelled)`，`run_goal` 把状态改为 Paused |
| set / resume / clear | `idle_agent()`：`try_lock` + 确认 `state.active` 为空 | 需要改 Agent；运行中直接报错并提示先 Esc / pause |

`start_goal`（control.rs:453）有一个顺序细节：它拿着 Agent 的锁调用 `set_goal`，然后**先释放锁**再调用 `start()`。如果不释放，`start()` 里 spawn 的后台任务会在 `agent.lock().await` 上等待，这本身不会死锁，但 `start` 失败时的回滚需要再拿锁。所以失败路径用 `try_lock` 调 `abort_goal_start`，把刚设成 Active 的目标改回 Paused，维持不变量。

暂停标志的清理：`run_goal` 开头 `store(false)`。如果用户在最后一轮按了 pause、而这一轮恰好完成了目标，标志会残留，下一次运行开始时清掉，不会影响新目标。

### 6.7 快照与事件

- `RuntimeSnapshot.goal: Option<Arc<Goal>>`：快照会在**每个事件**时被整体克隆一次并广播（watch channel），用 `Arc` 让克隆只是增加引用计数。另一个原因是 clippy 的 `large_enum_variant`：`RuntimeReply::Snapshot` 已接近阈值，`RuntimeReply` 上加了 `#[allow]` 并写明理由。
- `GoalUpdated { goal: Option<Goal> }`：每轮开始、状态变化、清除（`None`）时发出。宿主只要“收到就覆盖”，不需要自己推导状态。
- `GoalTurnFinished { turn, text }`：见 6.9。
- `RunResult.goal`：运行结束时的目标，供 `mako run --json` 和 serve 客户端一次拿到结果，不必再查询。

所有新字段都是 `#[serde(default)]` / `skip_serializing_if`，旧客户端忽略未知事件类型即可，`protocol_version` 不变。

### 6.8 持久化

- `Session.goal` 是可选字段，旧会话文件没有它也能读，`version` 仍为 1。`Goal` 使用 `deny_unknown_fields`，防止手改的会话文件里混入拼错的字段而被静默忽略。
- 写盘时机：`model_loop` 每步都会 `checkpoint()`（已有逻辑），目标状态跟着一起保存；`run_goal` 收尾再写一次；`clear_goal` 也写。
- 读盘：`Agent::set_session(resume=true)` 之后立刻调用 `settle_loaded_goal`（agent.rs:205），把 `active` 改为 `paused` 并写明“会话恢复”。场景是进程被杀或崩溃：此时没有任何运行在进行，如果保持 active，状态栏会撒谎；如果自动开跑，用户一打开就开始花钱改文件。
- `/new`：`new_conversation` 里 `candidate.goal = None`（extensions.rs:199）。

### 6.9 TUI 渲染细节

**中间轮的回答**：流式厂商会边生成边发 `ModelTextDelta`，文字积累在 `view.partial`，下一步开始时由 `StepStarted` 落到对话里。但**非流式**厂商（配置 `streaming = false`）只在整个 run 结束的 `Completed` 里给出文字，中间轮的回答就丢了。所以 Runtime 在每轮结束且目标继续时发 `GoalTurnFinished{text}`，TUI（lib.rs:418）的处理是：`partial` 非空就用 `partial`（流式，已经在屏幕上积累），否则用 `text`。这样两种厂商都只显示一次。

**完成说明的显示时机**：`GoalUpdated`（状态变为完成）在 `Completed` **之前**到达，如果立刻显示“目标已完成”，它会出现在最终回答上方，读起来很怪。所以 `goal_event`（lib.rs:232）只把说明存进 `view.goal_note`，等 `Completed` / `Cancelled` / `Failed` 渲染完自己的内容后再追加。

**续跑分隔线**：`goal_event` 收到 `turns > 1` 的 Active 事件时，插入“目标模式 · 自动继续第 n/m 轮”。

**状态栏**：`goal_badge`（lib.rs:1039）——运行中显示“目标 n/m 轮”，暂停/受阻/预算用尽时显示对应状态，完成后不显示（避免永久占位）。计划模式徽标优先，因为两者互斥。

**运行中允许的命令**：`commands::allowed_while_running` 只放行 `/goal`、`/goal status`、`/goal pause`；其余 `/goal …` 在运行中会被已有的统一拦截提示拒绝。

### 6.10 无界面：`mako run --goal` 与 `chat`

原来的 `run_once_with_images` 是“先订阅事件，再提交任务，再等待结束”。目标模式要先调 `set_goal` 拿到 `run_id`，于是把等待部分抽成 `wait_run`（main.rs:531）。抽出来后订阅发生在启动之后，理论上任务可能在订阅前就已结束（例如参数错误立即失败），事件就收不到了。为此加了 `finished()`（main.rs:515）：订阅后先查一次快照，如果 `run_id` 匹配且已是终态，直接返回结果。

退出码：`print_result` 在 `result.goal` 存在且状态不是 `Complete` 时返回错误（退出码 1），脚本和 CI 不会把“预算用尽”误当成功。

### 6.11 SDK：空工具列表（provider.rs:208）

OpenAI 规范里 `tool_choice` 只有在提供 `tools` 时才有意义，部分兼容厂商对“`tool_choice: auto` + 空 `tools`”会直接返回 400。收尾调用是 Mako 第一次发出不带工具的请求，所以改为：`tools` 为空时两个字段都不发送。有单元测试覆盖两种情况。

### 6.12 token 计量

`usage_tokens`（goal.rs:488）优先读厂商的 `total_tokens`，没有就用 `prompt_tokens + completion_tokens`，都没有记 0。需要理解的一点：**每一次模型调用都会把完整上下文作为 prompt 重新计费**，所以 token 消耗随对话变长大致呈二次增长，一个 10 轮的目标很容易消耗几十万 token。这也是轮数上限必有、token 预算推荐配合使用的原因。没有用本地估算值，因为预算是为了控制真实花费，应以厂商账单口径为准。

### 6.13 边界情况一览

| 情况 | 行为 | 代码位置 |
|---|---|---|
| 计划模式中 `/goal` | 拒绝，提示先 `/plan off` | `set_goal` / `prepare_resume` |
| 目标已完成再 resume | 拒绝，提示设新目标 | `prepare_resume` |
| token 预算已用完再 resume 且未提高 | 拒绝 | `prepare_resume` |
| 运行中 set/resume/clear | 拒绝，提示 Esc 或 pause | `idle_agent` / `clear_goal` |
| 空闲时 `/goal pause` | 拒绝：“目标没有在运行” | `RuntimeHandle::pause_goal` |
| 运行中插话 | 照常在下一步送达，属于同一目标运行 | `model_loop` 的 `deliver_steering` |
| 普通消息 / `/retry` 遇到暂停的目标 | 当普通对话处理，不拉起目标，也不提供 `update_goal` | `goal_active()` 只认 Active |
| 提交文本 `/goal …`（如 JSONL `submit`） | 当普通文本发给模型 | `run_inner` 不解析 `/goal` |
| 模型在收尾阶段调用工具 | 返回 denied，不执行 | agent.rs:531 |
| 子代理调用 `update_goal` | 白名单拒绝 | `allowed_tools` 原有逻辑 |
| 进程被杀，会话里是 active | 加载时变为 paused | `settle_loaded_goal` |

### 6.14 以后怎么扩展

- **确定性验证命令**（如 `--check "cargo test"`）：在 `goal_loop` 第 1 条检查处，状态为 `Complete` 时先执行命令；失败就把状态改回 Active、把输出作为续跑消息内容，继续下一轮。需要 shell 权限，应走现有审批。
- **独立评审模型**：同样挂在第 1 条检查处，或者在每轮结束（第 5 条之前）调用一次评审，把“不通过的理由”写进续跑消息。需要在配置里新增评审模型。
- **出错自动重试**：在 `run_goal` 收尾判断 `outcome` 的错误类型，对网络类错误等待后重新进入 `goal_loop(fresh=false)`，并限制次数。

## 7. 测试与验收

- 单元测试：命令解析（各种参数、别名、非法值）；状态机（complete / blocked / 空转 / 轮数上限收尾 / token 预算 / 暂停标志 / 取消 / 会话恢复 active→paused / 清除）；`request_body` 空工具不发 `tools`。
- PTY 实机验收 `scripts/acceptance_goal.py`：本地模拟 OpenAI 兼容服务（不花钱），真实编译的 `mako tui` 在伪终端中运行，覆盖：设置目标后自动连续多轮写文件、续跑提示送达、`update_goal complete` 结束、状态栏与 `/goal` 状态、空转自动暂停后 `/goal resume`、轮数上限触发无工具收尾、会话文件中目标持久化、`--resume` 后 active 不会自动运行。
- 无界面：`mako run --goal` 同一模拟服务跑通，`--json` 输出带 goal。

## 8. 风险

| 风险 | 缓解 |
|---|---|
| 模型过早宣称完成 | 完成审计提示 + 必须附证据摘要并展示给用户 + 可 resume |
| 无人值守时花费失控 | 轮数上限必有；可选 token 预算；空转检测 |
| 目标运行中被审批卡住 | 与普通任务相同：等待用户审批；无人值守请提前用 `--allow-write/--allow-shell` 或会话授权 |
| 目标描述里夹带指令 | system 提示中明确目标是用户数据，不高于系统规则；权限仍由宿主审批决定 |

## 9. 后续可做

- 可选的确定性验证命令（如 `--check "cargo test"`）：模型声明完成后由 Runtime 执行，失败则自动继续。需要 shell 权限和审批设计，本期不做。
- 可选的独立评审模型（Claude Code 做法），在配置了便宜模型时启用。
- 出错后的自动重试与退避（目前出错即暂停，由用户 resume）。
