# Hooks（生命周期钩子）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-16 | 初版：7 个事件（SessionStart、UserPromptSubmit、PreToolUse、PostToolUse、Stop、SubagentStop、PreCompact），command 类型，与 Claude Code 同格式的配置、stdin、退出码和 JSON 输出；用户配置 + 需要信任的项目配置；`/hooks`、`--trust-project-hooks` |

## 1. 结论

Hooks 让用户在 Agent 循环的固定位置自动运行自己的 shell 命令，并用命令的结果影响接下来发生的事：

- **工具调用前（PreToolUse）**：拦截危险命令、改写参数、免审批放行或强制审批。
- **工具调用后（PostToolUse）**：跑格式化/lint，把问题作为反馈交给模型；或直接结束任务。
- **提交消息时（UserPromptSubmit）/ 会话开始时（SessionStart）**：给模型补充上下文（分支名、待办、项目约定），或拦下含敏感信息的消息。
- **准备结束时（Stop / SubagentStop）**：检查“测试跑了没有”，没跑就让 Agent 继续干。
- **压缩前（PreCompact）**：通知脚本，比如先备份完整对话。

核心设计只有两句话：

1. **协议照搬 Claude Code**。配置结构（事件 → matcher 分组 → handler）、stdin JSON 字段、退出码 0/2/其它的含义、JSON 输出字段（`continue`、`decision`、`hookSpecificOutput.permissionDecision`、`updatedInput`、`additionalContext`…）都一样，matcher 还能用 Claude Code 的工具名（`Bash`、`Edit`、`Write`…）。为 Claude Code 写的大部分 hook 脚本可以直接复用。
2. **一个工具调用只有一个“咽喉点”**。所有真正执行的工具调用，不管来自模型直接调用、Code Mode 脚本、子代理还是队友，都经过 `Agent::execute_tool_call`。PreToolUse / PostToolUse 只插在这里，所以不会漏也不会重复。

信任模型与 MCP 一致：`--config` 指定的用户 TOML 里的 hooks 总是生效；工作区里的 `.mako/settings.json` / `.mako/settings.local.json` 会在本机执行命令，必须用户确认（`/hooks trust` 或 `--trust-project-hooks`）后才运行。

## 2. 背景与问题

截至 0.10.0，Mako 能通过 AGENTS.md、rules、skills 告诉模型“应该怎么做”，但这些都是**给模型看的文字**，模型可以不照做。用户真正需要的是一些**确定性**的保证：

- “任何时候都不能 `rm -rf`”——靠提示词约束，模型偶尔还是会试；靠审批，用户每次都要手动拒绝。
- “每次改完文件都跑一遍 `cargo fmt`”——让模型记住很不可靠，而且浪费轮次。
- “结束前必须跑过测试”——模型经常直接宣布完成。
- “把当前 git 分支、未完成的 issue 告诉模型”——每次手动粘贴很麻烦。

这些需求的共同点是：**在固定时机运行一段用户写的程序，程序的结果有约束力**。Claude Code、Codex、Gemini CLI 都用 hooks 解决这个问题，其中 Claude Code 的协议最成熟、生态里现成脚本最多。

难点：

1. **插入点**：Mako 的工具调用有很多入口（模型直接调用、`execute_code` 脚本里的嵌套调用、子代理、团队模式的队友），还有一批“内部控制工具”（`update_todos`、`present_plan`、`update_goal`、团队工具…）。hook 插在哪里才能覆盖全、不重复？
2. **与审批的关系**：hook 说“放行”时要不要跳过审批？说“拒绝”时是否还要打扰用户？
3. **安全**：克隆来的仓库里放一个 `.mako/settings.json`，打开 Mako 就能在你电脑上执行任意命令——必须防住。
4. **不能卡死**：hook 超时、hook 自己启动后台进程、用户按 Esc 取消、Stop hook 永远不让结束，都不能让 Agent 挂住。

## 3. 目标与非目标

**目标**

1. 支持最常用的 7 个事件，覆盖“拦截 / 改写 / 反馈 / 补充上下文 / 不让结束”五类用法。
2. 与 Claude Code 协议兼容，现成脚本少改或不改就能用。
3. 所有执行的工具调用都经过 hook，包括 Code Mode 嵌套调用、子代理、队友。
4. 项目 hooks 默认不运行，需要明确信任；文件内容变了信任自动失效。
5. 超时、取消、后台进程、无限阻止都有兜底。

**非目标（本版不做）**

- `http` / `prompt` / `agent` / `mcp_tool` 类型的 handler：只支持 `command`。
- `SessionEnd`、`Notification`、`PermissionRequest`、`PostToolUseFailure` 等其它事件。
- 异步 hook（`async`）、`if` 条件、`once`、`onFailure`。
- ~~用户级全局配置目录~~：本方案编写时还没有。之后由 [custom-providers](../../custom-providers/04-engineering/technical-design.md) 加入了 `~/.mako/config.toml`，用户 hooks 可以写在里面。
- 读取 `.claude/settings.json`：理由见 4.6。

## 4. 架构与数据流

### 4.1 分层

```
apps/mako (宿主)                     mako-runtime                          mako-sdk
┌──────────────────────┐   set_hooks  ┌───────────────────────────────┐   ┌────────────────────────────┐
│ build_agent()        │────────────▶│ Agent { hooks: Arc<Hooks> }   │   │ hooks.rs                   │
│  Hooks::load(...)    │             │                               │   │  HookSettings  (配置结构)   │
│ ui.rs announce_hooks │             │ agent/hooks.rs                │   │  compile()     (校验+展开)  │
│ main.rs hook_hints   │             │  run_hooks()  ──────────────────▶│  Hooks::run()  (匹配+并行)  │
│ TUI /hooks, trust    │──hooks()──▶ │  prompt_hooks / stop_hooks    │   │  execute()     (起进程)     │
└──────────────────────┘ RuntimeHandle│  pre_compact_hooks            │◀──│  HookOutcome::absorb (归并) │
                                     │ agent.rs execute_tool_call    │   └────────────────────────────┘
                                     │  (PreToolUse / PostToolUse)   │
                                     └───────────────────────────────┘
```

分工原则：**mako-sdk 只负责“跑命令并把结果归并成一个结构体”，不知道这个结构体对 Agent 意味着什么；mako-runtime 决定“阻止”在不同事件里分别是什么效果。** 这样 sdk 可以完全脱离 Agent 单独测试（`crates/mako-sdk/src/hooks.rs` 的单元测试），runtime 的测试只关心语义。

### 4.2 核心数据结构（`crates/mako-sdk/src/hooks.rs`）

| 结构 | 作用 |
|---|---|
| `HookEvent` | 7 个事件的枚举。方法 `uses_matcher()`（哪些事件看 matcher）、`can_block()`（退出码 2 是否有阻止效果）、`stdout_is_context()`（普通 stdout 是否当作模型上下文） |
| `HookSettings` / `MatcherGroup` / `HandlerConfig` | 配置的反序列化结构，TOML 和 JSON 共用：`{事件: [{matcher, hooks: [{type, command, timeout}]}]}` |
| `Matcher` | 编译后的 matcher：`All` / `Names(Vec)` / `Regex` |
| `Handler` | 编译后的一条 handler：事件、matcher、命令、超时、来源（`HookSource::User` 或 `Project(path)`） |
| `Hooks` | 一个工作区的全部 hooks。`RwLock<State>` 里放用户 handler、项目 handler、项目是否已信任；`Arc` 共享给主代理、子代理和队友 |
| `Run` | 一条命令的原始结果：退出码、stdout、stderr、失败原因（启动失败/超时） |
| `HookOutcome` | 一个事件所有 handler 结果的**归并**：`block`（阻止原因）、`permission`（Allow/Ask）、`updated_input`、`context`、`halt`（`continue:false`）、`notices`（只给用户看的提示） |

为什么 `Hooks` 用 `RwLock` 而不是每次 clone 一份？因为 `/hooks trust`、`/reload`、`/new` 都要改“是否信任”，而 hooks 同时被子代理和队友（它们是独立的 `Agent`，在团队模式下并发运行）共享。`RwLock` 让所有持有者立即看到新状态；读远多于写，读锁几乎无竞争。注意 `run()` 在**拿到要执行的 handler 列表后就释放读锁**（`select()` 返回 clone 的 `Vec<Handler>`），跑命令期间不持锁，所以执行中的 `/hooks trust` 不会被卡住。

### 4.3 一次工具调用的时序（PreToolUse → 审批 → 执行 → PostToolUse）

```
模型返回 tool_call(run_command, {"command":"rm -rf build"})
   │
   ▼  agent.rs model_loop：内部控制工具（todos/plan/goal/team/view_image/execute_code…）走各自分支，
   │  其余全部进入 execute_tool_call  ← 唯一咽喉点；Code Mode 嵌套调用、子代理、队友也走这里
   ▼
execute_tool_call(&self, call)
   1. 白名单检查（子代理 tools）
   2. run_hooks(PreToolUse, target = "run_command", {tool_name, tool_input, tool_use_id})
        └─ Hooks::run → select() 按 matcher 选出 handler（"Bash" 也能匹配 run_command）
                     → JoinSet 并行启动每个命令，stdin 写入 JSON
                     → 按配置顺序 absorb() 归并
        ├─ halt  → request_halt(reason)，返回 blocked_by_hook（本批结束后整个任务停止）
        ├─ block → 返回 {"ok":false,"blocked_by_hook":true,"error":"PreToolUse hook 阻止了此调用：…"}
        │          （不弹审批、不执行；模型看到原因）
        ├─ updated_input → 用新参数替换 call（Cow::to_mut）；后续审批预览、执行、PostToolUse 都用新参数
        └─ permission = Allow / Ask 记下来
   3. 团队文件归属检查
   4. prepare_change（为审批预览和 /undo 读旧内容）
   5. 审批：
        Allow 且本轮用户没拒绝过同一操作 → 直接通过
        Ask   → approvals.request(always_ask = true)，即使已“本会话允许”也弹窗
        否则  → 原有流程
   6. 执行工具
   7. run_hooks(PostToolUse, {tool_name, tool_input, tool_response, tool_use_id})
        ├─ block   → result["hook_feedback"] = 原因（工具已执行，只能反馈）
        ├─ context → result["hook_context"]
        └─ halt    → request_halt
   ▼
model_loop：整批工具结果写入会话、checkpoint 后检查 take_halt()，有则结束本次任务
```

### 4.4 提示词和结束的时序

```
run_inner(prompt)
   ├─ 斜杠命令/模式命令解析（/plan、/team、/skill 展开…）
   ├─ prompt_hooks()                       ← 只在主代理（depth == 0）
   │    ├─ 本会话第一次？→ SessionStart(source = startup | resume | clear)
   │    └─ UserPromptSubmit({prompt})
   │         ├─ block / halt → 返回 RunResult("这条消息被 … 拦截")，消息不进会话、不请求模型
   │         └─ context（含 SessionStart 的）→ 附在用户消息后面：<hook_context>…</hook_context>
   └─ model_loop
        └─ 模型给出最终文字（无工具调用）、插话和队友都处理完之后：
             stop_hooks(answer, stop_hook_active = 已经被拦过)
               ├─ depth == 0 → Stop；子代理/队友 → SubagentStop
               ├─ block → 追加一条 user 消息 <hook_feedback event="Stop">原因</hook_feedback>，continue 下一轮
               │          最多 MAX_STOP_BLOCKS = 5 次，同时受 max_steps 约束
               └─ 否则正常返回
compact()（自动或 /compact）开头 → pre_compact_hooks(trigger = auto | manual)，只通知不阻止
```

### 4.5 命令执行（`execute` / `spawn_and_wait`）

```
tokio::time::timeout(handler.timeout, spawn_and_wait)
   spawn: /bin/sh -c COMMAND（Windows: cmd /C）
          cwd = 工作区根目录
          env += MAKO_PROJECT_DIR, CLAUDE_PROJECT_DIR（兼容 Claude Code 脚本）
          stdin/stdout/stderr = piped, kill_on_drop, Unix 下 process_group(0)
   _group = ProcessGroup(pid)       ← Drop 时 kill(-pgid)，带走 hook 留下的后台进程
   join!( 写 stdin 后关闭, capture(stdout), capture(stderr), child.wait() )
```

- **为什么用 `join!` 同时做四件事**：如果先写完 stdin 再读 stdout，hook 输出超过管道缓冲区（64 KB）时会互相等待，形成死锁。并发进行就不会。
- **写 stdin 失败忽略**：不读 stdin 的 hook 可能早就退出了，写入会得到 broken pipe，这是正常情况。
- **超时 / 取消如何清理**：超时时 `timeout` 丢弃内部 future，`kill_on_drop` 结束 shell，`ProcessGroup` 的 Drop 结束整个进程组。用户按 Esc 时，`run_hooks` 里的 `tokio::select!` 丢弃 `Hooks::run` 的 future，`JoinSet` 被丢弃会 abort 所有任务，同样触发上面的清理。复用了 `tools.rs` 里 `run_command` 已经验证过的 `ProcessGroup` 和 `capture`（输出上限 32 KB）。
- **并行**：同一事件的多个 handler 用 `tokio::task::JoinSet` 并行跑（Claude Code 也是并行），但结果按**配置顺序**归并（`runs[index]`），保证输出顺序稳定、可测试。相同命令字符串只跑一次（用户配置和项目配置写了同一条时去重）。

### 4.6 配置来源与信任

| 来源 | 文件 | 何时生效 |
|---|---|---|
| 用户 | `--config` 指定的 TOML 里的 `[[hooks.事件]]` | 总是生效；格式错误直接启动失败（`validate_user`），避免“以为有保护其实没加载” |
| 项目 | `.mako/settings.json`、`.mako/settings.local.json` 里的 `"hooks"` | 信任后生效。`/hooks trust` 只对本次会话有效（`/new` 后失效）；`--trust-project-hooks` 对整个进程有效 |

信任的几个细节：

- **文件读取复用 `project::read_local`**：拒绝工作区外路径、符号链接、超过 64 KiB 的文件。
- **指纹**：`ProjectHooks.fingerprint` 保存项目文件原文。`/reload` 时如果内容变了，交互信任自动撤销（`reload_project`）——用户信任的是当时看到的命令，不是之后被改成的任何命令。
- **项目配置有问题只警告**：克隆来的仓库配置错了不应该让 Mako 打不开，出错的条目跳过，其它照常，警告在启动提示和 `/hooks` 里显示。
- **为什么不读 `.claude/settings.json`**：Mako 读 `.claude/skills` 这类“给模型看的文字”没有风险，但 hooks 是可执行的。为 Claude Code 写的 hook 脚本常常依赖 Claude Code 的工具参数（`file_path`、`old_string`），而 Mako 的参数是 `path`、`old_text`；静默运行它们可能误判，比如一个检查 `.tool_input.file_path` 的保护脚本在 Mako 里永远读到空值，相当于没保护。让用户显式复制到 `.mako/settings.json` 并检查一遍更安全。

## 5. 关键代码路径

| 位置 | 函数 | 做什么 |
|---|---|---|
| `crates/mako-sdk/src/hooks.rs` | `compile` | 校验事件名、matcher 正则、type、command、timeout，展开成 `Vec<Handler>`；错误变警告 |
| 同上 | `Matcher::parse` / `matches` | Claude Code 规则：空/`*` 全匹配；只含字母数字 `_ - , \| 空格` 是精确名列表；否则是不锚定的正则。工具名同时用 Mako 名和 Claude Code 别名（`tool_alias`）去匹配 |
| 同上 | `Hooks::load` / `reload_project` / `trust_project` / `reset_session_trust` | 读配置与信任状态机 |
| 同上 | `Hooks::select` | 取读锁，选出匹配且已生效的 handler，去重，clone 后释放锁 |
| 同上 | `Hooks::run` | 补 `hook_event_name`、`cwd`，JoinSet 并行执行，按顺序 `absorb` |
| 同上 | `execute` / `spawn_and_wait` | 起进程、写 stdin、读输出、超时与进程组清理 |
| 同上 | `HookOutcome::absorb` | 退出码和 JSON 输出 → `block` / `permission` / `updated_input` / `context` / `halt` / `notices` |
| `crates/mako-sdk/src/config.rs` | `Config.hooks`、`Config::validate` | 用户 TOML 的 `hooks` 字段，启动时严格校验 |
| `crates/mako-runtime/src/agent/hooks.rs` | `hook_input` | 公共字段：`session_id`（会话文件名或生成的 id）、`transcript_path`、`cwd`、`permission_mode`（plan/default）、子代理的 `agent_type` |
| 同上 | `run_hooks` | `listens()` 快速跳过；与取消竞争；把 notices 发成 `ProgressEvent::HookNotice` |
| 同上 | `prompt_hooks` / `stop_hooks` / `pre_compact_hooks` | 三类非工具事件的语义 |
| `crates/mako-runtime/src/agent.rs` | `execute_tool_call` | PreToolUse / PostToolUse、Allow/Ask 与审批的衔接 |
| 同上 | `model_loop` | Stop 拦截后续跑（`stop_blocks`）、批次结束后 `take_halt()` |
| 同上 | `run_inner` | 调用 `prompt_hooks`，拦截时直接返回，否则把上下文附到用户消息 |
| `crates/mako-runtime/src/agent/compaction.rs` | `compact` | 开头调用 `pre_compact_hooks` |
| `crates/mako-runtime/src/agent/extensions.rs` | `child_agent` / `reset_conversation_state` / `new_conversation` / `reload_project` | 子代理共享 hooks；`/new` 撤销交互信任并让 SessionStart 以 `clear` 再触发；`/reload` 重读项目 hooks |
| `crates/mako-runtime/src/approvals.rs` | `request(always_ask)`、`was_denied` | Ask 跳过会话授权捷径；Allow 不覆盖本轮已有的用户拒绝 |
| `crates/mako-runtime/src/control.rs` | `RuntimeHandle::hooks` | 宿主读取状态、执行 trust |
| `apps/mako/src/main.rs` | `build_agent`、`hook_hints`、`--trust-project-hooks` | 组装；非交互模式在 stderr 提示未信任的项目 hooks；`run` 模式打印 `[hook 事件] …` |
| `apps/mako/src/ui.rs` | `announce_hooks` | TUI 启动提示 |
| `crates/mako-tui/src/commands.rs` | `/hooks`、`/hooks trust`、`hooks_text` | 按事件列出 handler、来源、超时、是否信任、诊断 |
| `crates/mako-tui/src/lib.rs` | `ProgressEvent::HookNotice` 分支 | 对话区显示 `Hook · 事件：…` |

## 6. 输入输出协议（与 Claude Code 对照）

### 6.1 stdin

公共字段：`session_id`、`transcript_path`（未保存会话时为 null）、`cwd`、`permission_mode`（`default` / `plan`）、`hook_event_name`，子代理和队友另有 `agent_type`。

| 事件 | 额外字段 | matcher 匹配对象 |
|---|---|---|
| SessionStart | `source`: `startup` / `resume` / `clear` | `source` |
| UserPromptSubmit | `prompt` | 不使用 |
| PreToolUse | `tool_name`（Mako 名）、`tool_input`（JSON 对象）、`tool_use_id` | 工具名（含别名） |
| PostToolUse | 上面三个 + `tool_response`（Mako 工具结果，含 `ok`） | 工具名（含别名） |
| Stop / SubagentStop | `stop_hook_active`、`last_assistant_message` | 不使用 |
| PreCompact | `trigger`: `manual` / `auto`、`custom_instructions` | `trigger` |

### 6.2 退出码

| 退出码 | 含义 |
|---|---|
| 0 | 成功。stdout 是一个 JSON 对象时按 6.3 解析；否则对 SessionStart / UserPromptSubmit 当作模型上下文，其它事件忽略 |
| 2 | 阻止，stderr 是原因。PreToolUse：不执行；PostToolUse：作为 `hook_feedback` 给模型；UserPromptSubmit：消息不发送；Stop / SubagentStop：不让结束。SessionStart / PreCompact 不能阻止，只提示用户 |
| 其它 / 超时 / 启动失败 | 不阻止，提示用户“hook 失败，已忽略”，任务继续 |

### 6.3 JSON 输出

| 字段 | 支持的事件 | 效果 |
|---|---|---|
| `continue: false` + `stopReason` | 全部 | 工具事件：本批工具结束后停止任务；UserPromptSubmit：拦截；Stop：直接结束（优先于 block） |
| `systemMessage` | 全部 | 只显示给用户 |
| `decision: "block"` + `reason` | 可阻止的事件 | 同退出码 2 |
| `hookSpecificOutput.permissionDecision` | PreToolUse | `deny` = 阻止；`allow` = 跳过审批弹窗；`ask` = 即使已授权也弹窗。旧写法顶层 `decision: "approve"` 等同 `allow` |
| `hookSpecificOutput.permissionDecisionReason` | PreToolUse | deny 的原因 |
| `hookSpecificOutput.updatedInput` | PreToolUse | **整体替换**工具参数（必须是对象） |
| `hookSpecificOutput.additionalContext` | 全部 | 给模型的上下文（单条最多 10000 字） |

多个 handler 的归并规则：任何一个阻止就阻止（原因拼接）；`ask` 优先于 `allow`；`updatedInput` 后者覆盖前者；上下文按顺序拼接。

## 7. 设计决策与取舍

### 7.1 协议：兼容 Claude Code，而不是自己设计

**选择**：配置结构、字段名、退出码含义全部照搬。

**理由**：hooks 的价值很大程度来自现成脚本（“禁止改 .env”“改完自动 prettier”“通知到飞书”），Claude Code 生态里这类脚本最多。自己设计一套哪怕更“干净”，用户也得重写。代价是继承了一些历史包袱（`decision` 和 `permissionDecision` 两套写法、退出码 2 的特殊含义），但都写在 `absorb` 一个函数里，成本可控。

**放弃的方案**：Codex 风格的只读通知（只有 `notify` 命令，不能阻止）——满足不了“拦截危险命令”这个最核心的需求。

### 7.2 插入点：`execute_tool_call` 一处，而不是 `model_loop` 每个分支

**选择**：PreToolUse / PostToolUse 只在 `execute_tool_call` 里。

**理由**：`model_loop` 对每个 tool_call 有 6 个分支（goal、view_image、团队工具、todos/plan、extension、code_mode），再加 Code Mode 的嵌套调用走另一条路。如果在 `model_loop` 外层统一包一层，Code Mode 嵌套调用就漏了；如果每个分支都插，容易漏、容易重复（Code Mode 外层 `execute_code` 一次 + 嵌套每个调用一次）。`execute_tool_call` 是“真的会对外产生副作用的调用”的唯一入口，正好就是用户关心的范围。

**取舍**：内部控制工具（`update_todos`、`present_plan`、`update_goal`、团队工具、`activate_skill`、`run_subagent`、`view_image`、`execute_code` 本身）不触发 hook。它们不直接改文件、不跑命令；`run_subagent` 和 `execute_code` 内部的真实调用仍然会逐个触发。这比 Claude Code（`Task`、`TodoWrite` 也会触发）范围小，但语义更清楚：hook 管的是副作用。

### 7.3 PreToolUse 在审批之前

**选择**：顺序是 PreToolUse → 团队检查 → 审批预览 → 审批 → 执行。

**理由**：
- hook 能拦下的就不打扰用户——自动化规则应该先于人工判断。
- `updatedInput` 改写后的参数才是审批弹窗里显示的、`/undo` 记录的、真正执行的。如果先审批再改写，用户批准的就不是实际执行的内容，这是安全漏洞。

### 7.4 `allow` 的边界

**选择**：`allow` 只跳过交互审批弹窗；不能推翻本轮用户已经明确拒绝过的同一操作；非交互模式下也不能授予宿主没开的能力（没加 `--allow-shell` 时 `run_command` 依然失败）。

**理由**：hook 是用户自己（或用户信任的项目）写的，让它替用户点“允许”是合理的，这正是“自动放行安全命令”的用法。但用户亲口说过的“不”比脚本优先；而命令行权限开关是宿主层面的硬边界，hook 运行在它之下。实现上非交互模式没有 `Approvals`，执行时 `WorkspaceTools` 按启动权限检查，天然满足；交互模式用 `Approvals::was_denied` 检查。

### 7.5 PostToolUse 对成功和失败的调用都触发

Claude Code 把失败拆成了单独的 `PostToolUseFailure`。Mako 的工具结果统一是 `{"ok": bool, …}`，hook 读 `tool_response.ok` 就能区分，拆两个事件只增加配置负担。只要工具真的执行了就触发；被白名单、hook、用户拒绝或取消挡下的调用不触发（它们没有副作用可检查）。

### 7.6 上下文放在哪里

UserPromptSubmit / SessionStart 的上下文**附在同一条用户消息后面**（`<hook_context>` 标签），而不是另起一条消息或改系统提示词：
- 改系统提示词会破坏提示词缓存前缀（见 cache-hit-rate 方案），每次消息都变，缓存全失效。
- 另起一条 user 消息会产生连续两条 user，部分厂商对消息交替有要求。
- 代价：恢复会话或 `/history` 时能看到这段上下文。这其实也有好处——事后能知道模型当时看到了什么。

PostToolUse 的反馈放进工具结果的 `hook_feedback` / `hook_context` 字段，模型读工具结果时自然看到。系统提示词加了一句：hook 的阻止和反馈是用户自己的规则，要遵守、不要绕过。

### 7.7 Stop hook 的防死循环

Stop hook 每拦一次，Agent 就多跑一轮。脚本写错（比如永远 exit 2）会无限循环、烧 token。三层保护：
1. stdin 里的 `stop_hook_active`：已经被拦过一次时为 true，脚本可以据此放行（Claude Code 同款）。
2. `MAX_STOP_BLOCKS = 5`：一次任务最多被拦 5 次，之后无论如何结束。
3. `max_steps`：原有的轮数上限。

每次被拦都会给用户一条 `Hook · Stop：hook 要求继续工作（n/5）：原因` 的提示，用户不会困惑 Agent 为什么还在跑。

### 7.8 PreCompact 不能阻止

Claude Code 允许 PreCompact 用退出码 2 阻止压缩。Mako 的自动压缩是防止下一次请求超出上下文窗口的唯一手段，阻止了只会让下一次请求失败，所以这里只通知不阻止。手动 `/compact` 用户可以选择不执行，也不需要 hook 来拦。

### 7.9 并行执行、按顺序归并

并行是为了总耗时等于最慢的那个，而不是所有 hook 耗时之和。按配置顺序归并是为了结果确定：同样的配置、同样的输入，提示和上下文的顺序永远一样，测试可以写死断言。

### 7.10 超时默认 60 秒

Claude Code 新版默认 600 秒，但那是因为它支持 `async` 和长时间的 agent hook。Mako 的 hook 都是同步阻塞 Agent 的，10 分钟太长；60 秒对格式化、lint、简单检查足够。可按条配置 1..=600 秒。

## 8. 边界与已知限制

1. **Windows**：用 `cmd /C` 执行；超时只结束 `cmd` 本身，hook 启动的子进程可能残留（`run_command` 用 Job Object 解决了这个问题，hooks 暂未接入，因为 hook 正常应该很快退出）。
2. **工具参数名与 Claude Code 不同**：`tool_name` 用 Mako 名（matcher 可写别名），`tool_input` 是 Mako 的参数（`edit_file` 是 `path/old_text/new_text`，不是 `file_path/old_string/new_string`）。复用 Claude Code 脚本时要检查读取的字段名。
3. **hook 输出上限**：stdout/stderr 各 32 KB，单条上下文 10000 字，超出截断。
4. **不支持** `async`、`if`、`once`、`statusMessage` 等字段——会被接受但忽略，不会报错，便于直接粘贴 Claude Code 配置。
5. **`/reload` 发现项目 hooks 变化后撤销信任**，但目前只在 `/hooks` 里看得到“未信任”，没有单独提示。
6. **非交互模式（`run`/`chat`/`serve`）没有 trust 命令**，只能用 `--trust-project-hooks`。
7. hook 以当前用户身份运行，能做的事和用户在终端里一样多。用户配置里的 hook 等同于用户自己执行的命令，Mako 不做沙箱。

## 9. 测试

测试名本身就是需求清单。

**mako-sdk 单元测试**（`crates/mako-sdk/src/hooks.rs`）

| 测试 | 验证 |
|---|---|
| `matchers_follow_claude_code_rules_and_aliases` | 全匹配、精确名列表、正则、Claude Code 别名、非法正则 |
| `invalid_entries_become_warnings_and_strict_validation_fails` | 错误条目变警告、只跳过出错的那条；用户配置严格校验 |
| `user_toml_shape_parses` | `[[hooks.PreToolUse]]` TOML 写法 |
| `exit_codes_map_to_block_and_notices` | 0/2/其它退出码；SessionStart 不能阻止；普通 stdout 何时算上下文 |
| `json_output_controls_permission_input_and_halt` | allow/deny/updatedInput、decision block、continue:false、systemMessage、坏 JSON |
| `runs_commands_in_parallel_with_stdin_env_and_timeout` | 真实进程：stdin JSON、`MAKO_PROJECT_DIR`、cwd、并行（两个 handler 总耗时 < 2 秒）、matcher 过滤、超时终止 |
| `project_hooks_need_trust_and_lose_it_when_changed` | 未信任不运行；trust 后运行；内容不变 reload 保持信任、改变后撤销；`/new` 撤销；启动参数信任整个进程 |

**mako-runtime 集成测试**（`crates/mako-runtime/tests/hooks.rs`，假模型 + 真 shell）

| 测试 | 验证 |
|---|---|
| `pre_tool_use_exit_2_blocks_the_call_and_tells_the_model_why` | 别名 `Write` 匹配 `write_file`，文件没写，模型看到原因 |
| `pre_tool_use_can_rewrite_arguments_and_post_tool_use_adds_feedback` | updatedInput 真的改变了执行的命令；PostToolUse 收到改写后的输入和真实结果；hook_feedback / hook_context |
| `user_prompt_submit_adds_context_or_blocks_and_session_start_runs_once` | 上下文附在消息后；SessionStart 只在第一条；被拦的消息不发给模型也不进会话 |
| `stop_hook_sends_the_agent_back_once_then_lets_it_finish` | Stop 拦一次、模型收到反馈、`stop_hook_active` 第二次为 true、用户看到提示 |
| `a_stop_hook_that_always_blocks_is_capped` | 永远阻止的 Stop hook 最多续跑 5 次 |
| `continue_false_from_a_tool_hook_ends_the_run_after_the_batch` | `continue:false` 结束任务 |
| `untrusted_project_hooks_do_not_run_until_trusted` | 通过 RuntimeHandle：信任前不生效，信任后生效 |
| `permission_allow_skips_the_prompt_and_ask_overrides_a_session_grant` | 交互模式：allow 不弹窗直接写；ask 在“本会话允许写入”之后仍然弹窗 |

**真实二进制 PTY 验收**（`scripts/acceptance_hooks.py`）

用本地假模型和几段 shell 脚本驱动真实的 `mako tui`：启动提示发现项目 hooks → `/hooks` 列表显示“未信任” → `/hooks trust` → 提交任务：SessionStart 和 UserPromptSubmit 的输出到达模型 → 模型调用 `rm -rf build` 被 PreToolUse（matcher `Bash`）拦下且**没有弹出审批** → `list_files` 触发项目 PostToolUse（matcher `LS`）写日志 → Stop hook 拦一次，界面显示 `Hook · Stop`，模型继续后结束。

```bash
python3 -m venv work/qa-venv && work/qa-venv/bin/pip install pyte
cargo build --release
work/qa-venv/bin/python scripts/acceptance_hooks.py --binary target/release/mako
```
