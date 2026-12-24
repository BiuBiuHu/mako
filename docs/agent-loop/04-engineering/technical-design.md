# Agent 主循环：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，面向学习 |
| v1.1 | 2026-12-24 | 增加 5.7：0.8 至 0.11 新增功能在循环中的位置 |

> 阅读前提：知道“大模型 + 工具调用（function calling）”的基本概念即可。本文是整个 Mako 的“心脏”，建议在读其他技术方案之前先读它。

## 1. 一句话结论

Mako 的核心是一个 **“问模型 → 执行模型要的工具 → 把结果交回模型 → 再问”** 的循环，实现在 `crates/mako-runtime/src/agent.rs` 的 `Agent::model_loop`。循环每一轮（step）只做一件事：发一次模型请求；模型如果要调用工具，就按顺序执行完所有工具、把结果追加到对话里，进入下一轮；模型如果直接给出正文，就结束。所有其它功能（审批、压缩、计划模式、插话、子代理、看图）都是挂在这个循环的固定位置上的“钩子”。

## 2. 要解决的问题

一个编码 Agent 需要同时满足：

1. **能连续干活**：模型一次回复往往不够，需要“读文件 → 改文件 → 跑测试 → 再改”多轮推进。
2. **对话始终合法**：OpenAI 兼容 API 要求每个 `assistant.tool_calls[i].id` 后面都必须紧跟一条对应 `tool_call_id` 的 `tool` 消息，否则下一次请求直接 400。任何中断（取消、拒绝、出错）都不能留下“半截”对话。
3. **可中断、可恢复**：用户随时可以按 Esc；进程可能崩溃；会话文件下次要能接着用。
4. **有边界**：不能无限循环烧钱，也不能把上下文撑爆。
5. **与界面无关**：同一个循环要服务 TUI、`run`/`chat` 命令行、`serve` JSONL 子进程（未来的 GUI）。

## 3. 总体架构：四层分工

```mermaid
flowchart TD
  subgraph apps/mako["apps/mako（宿主 / 组装层）"]
    MAIN["main.rs：命令行解析、build_agent()"]
    UI["ui.rs：TUI 启动、凭证、模型切换"]
    BRIDGE["bridge.rs：serve JSONL"]
  end
  subgraph tui["crates/mako-tui（界面）"]
    VIEW["View：事件 → 屏幕"]
  end
  subgraph runtime["crates/mako-runtime（执行）"]
    HANDLE["RuntimeHandle：单任务调度、事件广播、快照"]
    AGENT["Agent：model_loop 主循环"]
    SESSION["Session：对话持久化与校验"]
    APPROVALS["Approvals：审批状态"]
  end
  subgraph sdk["crates/mako-sdk（能力）"]
    PROVIDER["ModelProvider / OpenAiCompatible"]
    TOOLS["ToolExecutor / WorkspaceTools / McpTools"]
    PROJECT["ProjectContext：AGENTS.md、skills…"]
  end
  MAIN --> HANDLE
  UI --> HANDLE
  BRIDGE --> HANDLE
  VIEW --> HANDLE
  HANDLE --> AGENT
  AGENT --> SESSION
  AGENT --> APPROVALS
  AGENT --> PROVIDER
  AGENT --> TOOLS
  AGENT --> PROJECT
```

依赖方向严格单向：`apps → tui → runtime → sdk`。SDK 不知道 Runtime 存在，Runtime 不知道 TUI 存在。这就是为什么 Agent 只通过一个回调 `emit: &dyn Fn(ProgressEvent)` 向外“说话”，而不是直接打印或画屏幕。

为什么分四层而不是一个 crate？

| 方案 | 取舍 |
|---|---|
| 四个 crate（采用） | 编译期就能保证 SDK/Runtime 不引入 Ratatui、Clap；`cargo build -p mako --no-default-features` 可得到无界面版本，给 GUI sidecar 用 |
| 单 crate + 模块 | 初期更快，但“Runtime 偷偷 println”这类越界很难被发现，GUI 接入时要大改 |
| 每个 provider/tool 一个插件 crate | 依赖最小，但当前只有一个 OpenAI 兼容实现，拆分收益不抵维护成本；公共 trait 已经留在 SDK，以后可以再拆 |

## 4. 核心数据结构

| 类型 | 文件 | 作用 |
|---|---|---|
| `Message` | `crates/mako-sdk/src/provider.rs` | 一条对话消息：`role`、`content`、`tool_calls`、`tool_call_id`、`images`，以及 `extra`（`#[serde(flatten)]` 收集厂商私有字段，如 `reasoning_content`，原样回放） |
| `Completion` | 同上 | 一次模型调用的结果：`message` + `usage` |
| `Session` | `crates/mako-runtime/src/session.rs` | 完整对话：`messages`（第 0 条永远是 system）+ `todos` + provider/model/workspace 身份 |
| `Agent` | `crates/mako-runtime/src/agent.rs` | 持有 provider、tools、session、各种预算和模式开关 |
| `RunResult` | 同上 | 一次任务的结果：最终文本、用了几轮、每轮 usage、是否因轮数上限暂停 |
| `ProgressEvent` | `crates/mako-runtime/src/events.rs` | 循环中发生的事：文本增量、思考增量、工具开始/结束、审批、压缩、待办… |

`Message.extra` 是一个值得注意的设计：Qwen 等模型的思考内容在 `reasoning_content` 字段里，DeepSeek/Kimi 等也各有私有字段。如果把它们丢掉，下一轮请求时模型会“失忆”甚至报错（有的厂商要求原样带回签名字段）。用 `flatten` 的 `Map<String, Value>` 兜住所有未知字段，SDK 不需要为每家厂商写特判。代价是切换模型时必须清空 `extra`（见 `Agent::switch_model`），因为 A 厂商的私有字段发给 B 厂商可能被拒绝。

## 5. 一次任务的完整数据流

以 TUI 里输入“修复 cargo test 的失败”为例：

```mermaid
sequenceDiagram
    participant U as 用户 / TUI
    participant H as RuntimeHandle
    participant A as Agent
    participant P as ModelProvider
    participant T as ToolExecutor
    U->>H: submit(prompt)
    H->>H: start()：检查空闲、run_id+1、emit Started
    H->>A: tokio::spawn → run_with_control(prompt, token, progress)
    A->>T: tools.prepare()（等待 MCP 连接）
    A->>A: run_init / mode_command（/init、/plan、/approve 特殊处理）
    A->>A: refresh_system()：重建 system prompt
    A->>A: 追加 user 消息
    loop model_loop：step = 1..=max_steps
        A->>A: deliver_steering()（插入插话）
        A->>A: 估算 token ≥ 80% → compact()
        A->>P: complete_streaming(messages, tool_defs, delta 回调)
        P-->>A: Completion（文本或 tool_calls）
        alt 没有 tool_calls
            A->>A: 追加 assistant 消息，checkpoint()，返回 RunResult
        else 有 tool_calls
            A->>A: 整批校验（≤32 个、ID 唯一）
            A->>A: 追加 assistant 消息
            loop 每个 tool_call（顺序执行）
                A->>A: 审批（需要时阻塞等待用户）
                A->>T: execute / execute_approved
                T-->>A: {"ok":..., "result"/"error":...}
                A->>A: 追加 tool 消息，emit ToolFinished
            end
            A->>A: checkpoint()（保存会话）
        end
    end
    A-->>H: Result<RunResult>
    H->>U: emit Completed / Failed / Cancelled
```

### 5.1 入口：`run_with_control`

位置：`crates/mako-runtime/src/agent.rs` → `Agent::run_with_control`

1. 取走 `pending_images`（`std::mem::take`）：图片只属于这一条消息，无论成功失败都不会“粘”到下一条。
2. `tools.prepare()`：MCP 服务器在后台连接，第一次运行要等它们就绪，模型才能看到这些工具。用 `tokio::select!` 和取消信号赛跑，保证等待期间也能按 Esc。
3. `run_init`（`/init` 命令，见 init-command 方案）或 `run_inner`。
4. **出错时也 `checkpoint()`**：即使失败，已经追加的消息也要落盘，下次 `/retry` 能接着干。

### 5.2 预处理：`run_inner`

- `mode_command`（`agent/planning.rs`）识别 `/plan`、`/plan off`、`/approve`：有的直接本地回复，不调用模型；有的改写成真正的任务文本。
- `refresh_system()`（`agent/extensions.rs`）：每次任务开始都重新拼 system prompt = 基础提示 + 审批说明 + 当前会话授权 + 项目指令/规则/skills 目录 + 待办和计划模式说明。为什么每次重建？因为项目文件、授权、待办都可能在两次任务之间变化，而 system 是唯一能“覆盖式更新”的消息。
- `/skill NAME TASK` 把 skill 正文拼进 user 消息；`/agent NAME TASK` 直接走 `delegate`（子代理）不进主循环；`/compact` 走 `manual_compact`。
- 把 user 消息（含图片）追加到 `session.messages`。

### 5.3 主循环：`model_loop`

每一轮按固定顺序做以下事情，**顺序本身就是设计**：

| 顺序 | 动作 | 为什么在这个位置 |
|---|---|---|
| 1 | `deliver_steering` 投递插话 | 此刻对话一定以 user 或完整的 tool 结果结尾，插入一条 user 消息是合法的（见 mid-run-steering 方案） |
| 2 | 估算 token，≥ 80% 预算就 `compact` | 必须在发请求前压缩；每个任务最多自动压缩 `MAX_AUTO_COMPACTIONS` 次，防止“压缩 → 仍超 → 再压缩”死循环 |
| 3 | 本地字节预算 `max_context_bytes` 兜底检查 | token 是估算值，字节数是硬上限，防止估算失准时把几 MB 的请求发出去 |
| 4 | `emit(StepStarted)` | UI 用来显示“第 N 轮”并把上一轮流式文本定稿 |
| 5 | `provider.complete_streaming(...)` 与取消信号 `select!` | `biased;` 让取消优先：按 Esc 后不再等待模型 |
| 6 | `record_usage` + `emit_context_usage` | 用厂商返回的真实 prompt_tokens 校准下一轮估算（见 context-usage 方案） |
| 7 | 分支：无工具调用 → 结束；有工具调用 → 执行 | 见下 |

**无工具调用的分支**

- 正文为空：推理模型偶尔只输出思考不输出正文。此时**不把空消息写进对话**，用原对话再问一次（`retried_empty`，只重试一次），仍为空就给出友好提示结束，而不是报错。
- 正文非空：追加 assistant 消息并 `checkpoint()`。如果这期间用户插话了（`has_steering`），`continue` 进入下一轮让模型回应插话，而不是直接结束。

**有工具调用的分支**

1. **整批先校验，再产生任何副作用**：数量 ≤ 32；每个 `id` 非空、类型为 `function`、在整段对话里唯一。为什么整批？如果第 3 个调用的 ID 重复，而第 1、2 个已经改了文件，我们就既无法保存合法对话、又已经产生副作用，状态最难恢复。
2. 追加 assistant 消息（含 tool_calls）。
3. **顺序**执行每个调用，每个调用都一定产生一条 `tool` 消息——成功、失败、拒绝、取消都有。这保证了第 2 节说的“对话始终合法”。
4. 特殊工具在通用路径之前拦截：`view_image`（把图片作为下一条 user 消息附上）、`update_todos`、`present_plan`、计划模式下被禁止的写工具。
5. 通用路径：白名单检查（子代理）→ `prepare_change`（为审批预览和撤销记录旧内容）→ 审批 → 执行（`execute_reviewed`）。
6. 整批执行完 `checkpoint()`，再检查取消；若本轮提交了计划（计划模式），把计划作为 assistant 消息结束本轮。

**为什么工具顺序执行而不是并行？**

| 方案 | 取舍 |
|---|---|
| 顺序执行（采用） | 模型常常一次发出“写文件 A、再运行测试”，有隐含先后依赖；审批弹窗一次只能展示一个；取消时“哪些执行了、哪些没执行”是清晰的前缀 |
| 只读工具并行、写工具串行 | 能省一些时间，但要分析依赖、合并事件顺序，UI 的工具列表会乱序；目前瓶颈在模型而非工具，收益小 |
| 全部并行 | 两个 `edit_file` 改同一文件会互相覆盖，不可接受 |

### 5.4 轮数上限：暂停而不是失败

循环跑满 `max_steps`（默认 100，见 `crates/mako-sdk/src/config.rs`）后：

- 主代理返回 `RunResult { paused: true, .. }`，提示“输入框为空时按 Enter 或 /retry 继续”。此时对话以完整的 tool 结果结尾，`continue_with_control` 可以不重复 user 消息就接着跑。
- 子代理（`depth > 0`）则直接报错，因为子代理没有“继续”入口，父代理需要知道它没完成。
- `run` 命令行模式会把 `paused` 当作失败退出码，防止脚本把“没做完”当作“成功”（`apps/mako/src/main.rs` 的 `print_result`）。

这是 2026-12-12 交互复盘时用户的决定：轮数上限是保护性刹车，不代表任务失败。

### 5.5 取消

取消通过 `tokio_util::sync::CancellationToken` 传递：

- 每个等待点（模型请求、审批、工具执行、MCP 准备）都和 `cancellation.cancelled()` 做 `select!`，并用 `biased;` 保证取消优先。
- 已发出的 tool_calls 中，被中断的和还没轮到的都会补一条 `cancelled_tool_result()`，对话依然合法；随后 `checkpoint()` 落盘。
- 最终返回 `Err(Cancelled)`，Runtime 据此发 `RuntimeEvent::Cancelled` 而不是 `Failed`。
- **已产生的副作用不回滚**（文件已写、命令已跑），提示文案里明确告诉模型和用户“请检查实际状态”。回滚需要事务性文件系统，超出范围；单次文件写入可以用 `/undo`（见审批方案）。

### 5.6 子代理（`delegate`）

位置：`crates/mako-runtime/src/agent/extensions.rs` → `Agent::delegate`

子代理是“同一个 Agent 结构、全新的对话”：克隆 provider、tools、审批控制器，`depth = 1`，`max_steps ≤ 8`，`allowed_tools` 白名单只能比父级更窄，`session_path = None`（不落盘），不能再委派（`depth == 0` 检查）。子代理在父代理的循环里**同步**跑完（`Box::pin(child.run_with_control(...)).await`），结果作为 `run_subagent` 工具的返回值交给父代理。详细规则见 [项目定制技术方案](../../project-customization/04-engineering/technical-design.md)。

### 5.7 0.8 至 0.11 加入的挂接点

前面几节按 0.7.0 编写，主干至今没有变。后来的功能都挂在固定的位置上，一轮的完整顺序现在是：

```text
model_loop 的一轮
 1. deliver_steering()                      插话
 2. deliver_team_mail()                     队友消息
 3. 用量 ≥ 80% 且压缩不足 3 次 → compact()     PreCompact hook
 4. 字节预算检查                              最后一道硬上限
 5. complete_with_retry()                   只对 StreamInterrupted 重试，间隔 1 秒、3 秒
 6. record_usage()、emit_context_usage()
 7a. 没有工具调用：
      空回答重试一次 → 保存 → 有插话？有队友在工作？Stop hook 阻止？→ 继续
      都没有 → 结束
 7b. 有工具调用：
      先校验整批（最多 32 个、ID 不重复）
      逐个分派：控制类工具 → 各自的分支
               execute_code → 脚本，内部再走 execute_tool_call
               其余 → execute_tool_call
      追加 view_image 的图片 → 保存 → 检查取消、hook 要求停止、计划已提交
```

`execute_tool_call` 是**所有真正执行的工具的唯一入口**，顺序固定：

```text
子代理白名单 → PreToolUse hook → 团队文件归属 → 审批 → 执行 → PostToolUse hook
```

Code Mode 脚本、子代理和队友都经过这里，所以新功能不需要各自重写权限检查。这也是读懂后来各篇方案的关键：先找到它挂在上面哪一步。

| 挂接点 | 功能 | 技术方案 |
|---|---|---|
| 第 1 步 | 运行中插话 | [mid-run-steering](../../mid-run-steering/04-engineering/technical-design.md) |
| 第 2 步、7a | 团队 | [agent-team](../../agent-team/04-engineering/technical-design.md) |
| 第 3 步 | 压缩 | [context-compaction](../../context-compaction/04-engineering/technical-design.md) |
| 第 5 步 | 断流重试 | [stream-resilience](../../stream-resilience/04-engineering/technical-design.md) |
| 7a、`execute_tool_call` | Hooks | [hooks](../../hooks/04-engineering/technical-design.md) |
| 7b | Code Mode | [code-mode](../../code-mode/04-engineering/technical-design.md) |
| `model_loop` 外层 | 目标模式：反复调用 `model_loop` | [goal-mode](../../goal-mode/04-engineering/technical-design.md) |

## 6. 关键设计决策汇总

| 决策 | 原因 | 放弃的方案 |
|---|---|---|
| 每轮结束都 `checkpoint()` 落盘 | 崩溃或强退后最多丢一轮；`Session::save` 会先 `validate()`，永远不会写出非法对话 | 只在任务结束时保存：一次长任务崩溃就全丢 |
| 一个 Runtime 同时只跑一个任务 | 对话是线性的，两个任务同时追加消息没有合理语义 | 任务队列：用户很难理解排队任务和当前对话的关系；插话（steering）已覆盖“运行中补充要求” |
| 工具结果统一为 `{"ok":bool, "result"/"error"}` JSON | 模型容易理解；UI 可以统一折叠显示；拒绝/取消额外带 `denied`/`cancelled` 字段，模型能区分“失败了可以重试”和“用户不让做” | 直接返回纯文本：模型分不清成功与失败 |
| 工具失败不终止任务 | 让模型自己读错误、换方法；这是 Agent 的核心价值 | 失败即终止：大量本可自愈的任务会中断 |
| `emit` 回调而不是返回事件流 | 循环内部是普通 `async fn`，比实现 `Stream` 简单；Runtime 在回调里加锁、编号、广播 | 让 Agent 返回 `impl Stream`：生命周期和借用复杂得多 |
| 空正文重试一次 | 推理模型偶发问题，重试成功率高；只重试一次避免烧钱 | 直接报错：用户体验差；无限重试：可能死循环 |

## 7. 边界与已知限制

- 没有并行工具执行，也没有并行子代理（子代理串行，单任务最多 4 次）。
- 取消不回滚副作用。
- 轮数、压缩次数、字节预算都是硬编码或配置项，普通任务没有“按花费”控制；[目标模式](../../goal-mode/04-engineering/technical-design.md)可以设置 token 预算。
- `/plan`、`/approve`、`/skill`、`/agent`、`/compact` 目前仍以字符串前缀的形式进入 Agent（`mode_command`、`strip_prefix`），这是交互复盘中指出的“三层解析”问题的残留；目标模式已改用类型化的 `RuntimeCommand`。

## 8. 测试

| 测试 | 覆盖 |
|---|---|
| `crates/mako-runtime/tests/runtime.rs` | 用脚本化假 provider（`scripted()`）驱动完整循环。例如 `cancellation_completes_pending_tool_pairing_and_saves_a_resumable_session`（取消后补齐 tool 结果、会话可恢复）、`provider_panic_does_not_leave_runtime_busy_forever` |
| `crates/mako-runtime/tests/interaction.rs` | `step_limit_pauses_and_continue_resumes_without_a_new_user_message`、`empty_answer_is_retried_once_then_ends_without_failing`、`continue_refuses_when_the_last_task_already_finished` |
| `crates/mako-runtime/tests/extensions.rs` | `delegated_agent_is_isolated_readonly_and_cannot_invent_tools` 等子代理隔离测试 |
| `scripts/acceptance_*.py` | 真实二进制 + PTY + 假模型服务器的端到端验收 |

假 provider 的写法值得学习：实现 `ModelProvider::complete` 返回预先排好的 `Completion` 队列，就能在没有网络、没有 Key 的情况下精确测试循环的每个分支。

## 9. 建议的代码阅读顺序

1. `crates/mako-sdk/src/provider.rs`：`Message`、`ModelProvider` trait（10 分钟）
2. `crates/mako-sdk/src/tools.rs`：`ToolExecutor` trait 的方法列表（10 分钟）
3. `crates/mako-runtime/src/agent.rs`：从 `run_with_control` 读到 `model_loop` 末尾（30 分钟）
4. `crates/mako-runtime/src/control.rs`：`RuntimeHandle::start`，看循环是怎么被调度的（15 分钟）
5. `crates/mako-runtime/tests/runtime.rs`：挑两个测试，看假 provider 怎样驱动循环

相关方案：[模型接入与流式](../../model-provider/04-engineering/technical-design.md) · [工作区工具](../../workspace-tools/04-engineering/technical-design.md) · [交互审批](../../interactive-approvals/04-engineering/technical-design.md) · [Runtime 控制与事件](../../runtime-control/04-engineering/technical-design.md) · [上下文压缩](../../context-compaction/04-engineering/technical-design.md)
