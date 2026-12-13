# 目标模式（/goal）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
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

C 的风险用三层兜底：续跑提示词里要求逐条“完成审计”（来自 Codex 的经验，要求用文件、命令输出、测试结果证明每条要求）；`update_goal` 必须附 `summary`（证据摘要），会显示给用户；用户随时可以 `/goal resume` 让它接着干。B 作为后续可选项保留（见 §8）。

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

## 6. 测试与验收

- 单元测试：命令解析（各种参数、别名、非法值）；状态机（complete / blocked / 空转 / 轮数上限收尾 / token 预算 / 暂停标志 / 取消 / 会话恢复 active→paused / 清除）；`request_body` 空工具不发 `tools`。
- PTY 实机验收 `scripts/acceptance_goal.py`：本地模拟 OpenAI 兼容服务（不花钱），真实编译的 `mako tui` 在伪终端中运行，覆盖：设置目标后自动连续多轮写文件、续跑提示送达、`update_goal complete` 结束、状态栏与 `/goal` 状态、空转自动暂停后 `/goal resume`、轮数上限触发无工具收尾、会话文件中目标持久化、`--resume` 后 active 不会自动运行。
- 无界面：`mako run --goal` 同一模拟服务跑通，`--json` 输出带 goal。

## 7. 风险

| 风险 | 缓解 |
|---|---|
| 模型过早宣称完成 | 完成审计提示 + 必须附证据摘要并展示给用户 + 可 resume |
| 无人值守时花费失控 | 轮数上限必有；可选 token 预算；空转检测 |
| 目标运行中被审批卡住 | 与普通任务相同：等待用户审批；无人值守请提前用 `--allow-write/--allow-shell` 或会话授权 |
| 目标描述里夹带指令 | system 提示中明确目标是用户数据，不高于系统规则；权限仍由宿主审批决定 |

## 8. 后续可做

- 可选的确定性验证命令（如 `--check "cargo test"`）：模型声明完成后由 Runtime 执行，失败则自动继续。需要 shell 权限和审批设计，本期不做。
- 可选的独立评审模型（Claude Code 做法），在配置了便宜模型时启用。
- 出错后的自动重试与退避（目前出错即暂停，由用户 resume）。
