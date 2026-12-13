# Code Mode（写代码调用工具）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-13 | 初版：`execute_code` 工具、内嵌 QuickJS、工具桥接与审批复用、MCP 工具按需发现、`/code` 开关与 `--code-mode` |
| v0.2 | 2026-12-13 | 扩写为学习型文档：整体架构图、一次调用的完整时序、取消时序、逐文件代码导读、QuickJS 基础概念与踩坑、测试地图、扩展指南 |

**阅读建议**：第 1–3 节讲“是什么、为什么做”；第 4 节是所有关键取舍；第 5 节是架构与时序；第 6 节逐个函数讲代码；第 7 节补充 QuickJS 与 Rust 桥接的背景知识；第 8–11 节是接口、测试、扩展和风险。只想看代码怎么跑的，直接读第 5、6 节。

## 1. 结论

打开 Code Mode 后，模型多了一个 `execute_code` 工具：它写一段 JavaScript，在 Mako 进程内的 QuickJS 沙箱里运行，脚本通过 `await tools.read_file({path})`、`await tools.mcp__github__search_issues({...})` 这样的调用使用 Mako 的全部工具。一次脚本可以完成“循环读 20 个文件、过滤、汇总”“连续调用三个 MCP 工具并拼接结果”这类原本需要很多轮模型调用的工作，中间结果留在脚本里，只把 `return` 的结果和 `console.log` 输出交回模型。

- **开关**：TUI 里 `/code` 打开、`/code off` 关闭；启动参数 `--code-mode` 让 `tui` / `run` / `chat` / `serve` 一开始就打开。状态栏显示“Code Mode”。默认关闭。
- **MCP 工具改为按需发现**：Code Mode 下 MCP 工具不再逐个塞进每次请求的工具定义，只在 `execute_code` 的说明里列出名字和一句话简介，脚本里用 `mako.describe(name)` 查参数，用 `mako.listTools(query)` 搜索。内置工作区工具（读写文件、搜索、命令）保持直接可调用。
- **安全边界不变**：脚本本身不能访问文件、网络、进程或环境变量；它能做的事情只有调用工具，而每一次工具调用都走和普通工具调用完全相同的路径：权限检查、交互审批（用户看到的是具体那一次 `write_file` / `run_command`）、文件改动记录（`/undo` 可撤销）、计划模式拦截。

一个直观的对比（第 9 节的验收脚本就是这个例子）：

```text
普通模式：模型 → read_file(a.rs) → 模型 → read_file(b.rs) → 模型 → mcp echo → 模型 → write_file → 模型 → 回答
          5 次模型请求，4 份工具结果全部进入对话

Code Mode：模型 → execute_code(脚本：读 a、读 b、调 MCP、写文件、return 汇总) → 模型 → 回答
          2 次模型请求，对话里只多 1 条工具调用 + 1 条结果
```

## 2. 背景与问题

Mako 0.7 已经支持 MCP。接入几个 MCP 服务器后有两个问题：

1. **工具定义吃上下文**：每个 MCP 工具的 JSON Schema 都会随每一次请求发送。几个服务器加起来几十个工具、上万 token，而一次任务往往只用其中一两个。
2. **中间结果绕模型一圈**：“列出所有 TODO 注释所在文件，逐个读取，统计每个模块的数量”需要模型一轮一轮地调用工具，每个中间结果都写进对话，既慢又占上下文，还会更早触发上下文压缩。

goose（v1.17 起）、Cloudflare 的 Code Mode 和 Anthropic 的 “code execution with MCP” 都给出了同一个答案：让模型写代码调用工具。理由是：

- 模型在训练中见过海量代码，写 `for` 循环、`filter`、`map` 比“在对话里一步步调用工具”更自然，出错更少。
- 循环、过滤、拼接这些纯逻辑在本地执行几乎零成本，而每一次模型往返都要付 token 和延迟。
- 工具定义可以“按需加载”：模型先看目录，需要时再查具体参数，而不是每次请求都带上全部 schema。

goose 的公开实验在一次修 bug 任务上省了约 30% token（单次实验，仅供参考）。

## 3. 目标与非目标

**目标**

1. 模型可以在一次工具调用里组合任意多次工具调用（有上限），只把需要的结果交回对话。
2. 接入大量 MCP 工具时，每次请求的工具定义体积不随 MCP 工具数线性增长。
3. 不引入新的权限通道：脚本能做的事 ⊆ 模型直接调用工具能做的事，审批粒度不变。
4. 不依赖用户机器上装 Node / Python / Deno；五个发布平台行为一致。
5. 可随时开关，关闭时 Mako 行为与 0.7 完全一致。

**非目标**

- 给脚本提供文件系统、网络或子进程 API（一律通过工具）。
- 模块导入（`import`）、npm 包、TypeScript 类型检查。
- 子代理里使用 Code Mode（子代理保持简单的直接工具调用）。
- 跨多次 `execute_code` 保留脚本变量（每次都是全新的运行时，见 4.6）。

## 4. 关键决策与理由

### 4.1 代码在哪里跑：内嵌 QuickJS，而不是调用外部解释器

| 方案 | 问题 |
|---|---|
| A. 调用用户机器上的 `node` / `deno` / `python` | 用户不一定装了，版本不可控；Windows 上路径和编码问题多；外部进程天然能访问文件和网络，等于绕过审批，要再做一层沙箱（容器、seccomp、Windows Job Object……每个平台一套） |
| B. 内嵌 Boa（纯 Rust JS 引擎） | 不需要 C 编译器，但编译体积和编译时间明显更大，执行速度慢，ES 兼容性不如 QuickJS |
| C. 内嵌 WebAssembly 运行时（wasmtime）跑 Python/JS | 二进制增加十几 MB，复杂度过高 |
| D. 内嵌 V8（`deno_core` / `rusty_v8`） | 性能最好，但二进制增加数十 MB，交叉编译困难，对“偶尔跑一段胶水代码”是杀鸡用牛刀 |
| **E. 内嵌 QuickJS（`rquickjs` 0.11，选用）** | 引擎约 1 MB；完整 ES2023（含 async/await、解构、可选链）；没有加载 quickjs-libc 的 `std`/`os` 模块时**没有任何 I/O 能力**，天然是沙箱；支持内存上限和中断回调，可以做超时与取消 |

为什么是 JavaScript 而不是 Python：模型写 JS 的能力最好、语法错误率低；JSON 是 JS 的原生字面量，工具参数和结果不需要任何类型转换；而可嵌入的 Python 解释器（RustPython 等）体积大、兼容性差。

为什么锁定 `rquickjs` 0.11：工作区 `Cargo.toml` 里 `rust-version = 1.85`，而 `rquickjs` 0.12 起要求 Rust 1.87。0.11 已有我们需要的全部 API（内存/栈上限、中断回调、`Promise::finish`），升级 MSRV 不在这次改动范围。`rquickjs-sys` 0.11 自带 Linux/macOS/Windows（x86_64、aarch64、musl）的预生成绑定，构建时不需要 bindgen/libclang，只需要 C 编译器编译 QuickJS 源码，五个发布目标的 CI 镜像都自带。

### 4.2 工具怎么桥接：同步宿主函数 + 通道，执行仍在异步运行时

QuickJS 运行在 `tokio::task::spawn_blocking` 的线程里。脚本调用 `tools.x(args)` 时，宿主函数把 `(name, argsJson, 回复通道)` 发到一个 tokio 通道，然后**阻塞等待**结果；运行时的异步一侧收到请求，按普通工具调用的完整流程执行（见 4.3），把结果送回。

| 方案 | 问题 |
|---|---|
| A. 在 JS 里用真正的异步 Promise，由 Rust future 驱动（rquickjs `AsyncRuntime`） | 引擎和 tokio 运行时交织：JS 值是 `!Send` 的，不能跨 `.await` 在线程间移动；取消、审批等待都要穿过 JS 的事件循环；收益只是脚本里可以并发调用工具，而审批本来就是串行的 |
| B. 把 JS 放在异步任务里直接 `block_on` 工具 | 在 tokio 工作线程里阻塞会卡住运行时（包括审批响应），可能死锁 |
| **C. 专用阻塞线程 + 同步宿主函数 + 通道（选用）** | 职责清晰：JS 线程只做计算，所有副作用在原有的异步路径上执行；`tools.x()` 直接返回结果值。模型写 `await tools.x()`（对普通值 await 照常可用）、`Promise.all([...])` 或直接 `tools.x()` 都能得到正确结果，不会出现“忘了 await 拿到 Promise”的错误 |

为什么用两种通道：请求方向用 `tokio::sync::mpsc`（JS 线程用 `blocking_send` 发，异步侧用 `recv().await` 收，两边各用自己擅长的方式）；回复方向每次新建一个容量为 1 的 `std::sync::mpsc::sync_channel`（JS 线程用阻塞的 `recv()` 等，异步侧 `send` 不会阻塞）。回复通道随请求一起发出去，天然实现“一问一答”的配对，不需要请求 ID。

脚本整体包在 `(async () => { ... })()` 里执行，所以模型可以直接写 `await` 和 `return`。

### 4.3 每一次嵌套调用都走原来的权限与审批路径

把 `model_loop` 中“单个工具调用”的处理（白名单、准备文件改动、交互审批、执行、记录 `/undo`、发出 `ToolStarted` 事件）抽成 `Agent::execute_tool_call`，模型直接调用和脚本调用共用它。因此：

- 审批弹窗里显示的是脚本里那一次具体调用（例如 `write_file src/a.rs` 的 diff），而不是一整段脚本。让用户审批整段脚本看似省事，但用户无法从代码里可靠判断会改什么（路径可能是运行时拼出来的），等于给了模型一张空白支票。
- “总是允许”的会话授权、`--allow-write` 等启动参数对脚本同样生效。
- 计划模式下仍可用 `execute_code` 做只读分析，脚本里的写操作会被拒绝。
- 用户拒绝一次之后，同一个脚本里后续所有需要权限的调用直接拒绝，并且错误抛回脚本。这对应普通模式下“被拒绝后不要重试或绕过”的规则——否则一个 `for` 循环会对每个文件弹一次审批，用户只能一路按拒绝。
- TUI 中嵌套调用像普通工具一样显示，缩进在 `execute_code` 行下方（`↳`，调用 ID 为 `父ID:code:序号`），用户能看到脚本实际做了什么、哪一步失败。

脚本里**不能**调用：`execute_code`（不递归）、`update_todos`、`present_plan`、`run_subagent`、`activate_skill`、`view_image`。这些工具会改变对话本身的结构（待办、计划、子任务、技能、图片消息），只有放在对话层面才有意义；而且它们需要 `&mut self`，在脚本执行期间（只借用了 `&self`，见 5.2）也无法安全调用。

### 4.4 工具失败如何呈现给脚本：抛异常

`tools.x()` 成功时返回工具结果的 `result` 字段（读文件就是 `{text, total_lines, truncated}` 对象），失败、被拒绝、被取消时抛出 `ToolError`（带 `tool`、`denied`、`cancelled` 字段）。

如果返回 `{ok:false}` 对象，模型写的脚本经常不检查就继续用，最后把错误伪装成了“结果为空”。异常默认会中止脚本并出现在返回给模型的 `error` 里，模型需要容错时自己写 `try/catch`。这也是大多数 SDK 的约定，模型最熟悉。

### 4.5 MCP 工具按需发现

Code Mode 下：

- 请求里的工具定义 = 内置工作区工具 + `execute_code` + 规划/扩展工具；**MCP 工具不再逐个列出**。
- `execute_code` 的说明里附一份目录：每个 MCP 工具一行 `名字 — 简介前 80 个字符`（最多 200 行），模型知道有什么。
- 脚本中 `mako.describe("mcp__x__y")` 返回完整参数 schema，`mako.listTools("关键词")` 按名字/简介搜索所有可用工具。

为什么内置工具仍然直接暴露：它们数量少（7 个）、定义短，而且是 coding agent 最高频的动作；直接调用时 TUI 能显示 diff 审批、工具详情折叠等专门的交互。全部藏进代码里会让简单任务（读一个文件）也必须写脚本，goose 的作者也指出 Code Mode 对单次简单调用更慢。

为什么目录放在工具说明里，而不是让模型先调用一个 `search_tools` 工具：多一次模型往返就抵消了省下的 token；一行一个名字的目录对几十个工具只有几百 token，可以接受。超过 200 个时只列前 200 个并提示用 `listTools`。

### 4.6 资源限制与取消

| 限制 | 取值 | 理由 |
|---|---|---|
| 脚本 CPU 时间 | 30 秒（不含等待工具结果和审批的时间） | 防止死循环；工具本身有自己的超时（命令 `timeout_secs`），用户审批可能要几分钟，不能算进来 |
| 单次脚本工具调用数 | 50 | 防止脚本里写出失控循环反复执行命令 |
| 内存 | 64 MiB，栈 1 MiB | 防止脚本撑爆宿主进程；1 MiB 栈在 tokio 阻塞线程默认 2 MiB 栈之内，深递归会得到 JS 的 `RangeError` 而不是进程崩溃 |
| 代码长度 | 100 000 字节 | 正常脚本远小于此，防止异常输入 |
| `console.log` 输出 | 20 000 字符，超出截断并注明 | 结果要回到上下文，过大会触发压缩 |
| `return` 结果 | JSON 序列化后 20 000 字符，超出截断 | 同上 |

“CPU 时间”的计算方式：`已过去的墙钟时间 − 在宿主函数里等待工具的累计时间`。宿主函数每次调用前后计时，累加到一个 `AtomicU64`；中断回调每次被引擎调用时做一次减法比较（见 6.7）。

Esc / Ctrl+C 取消时：中断回调立即让 JS 抛出**不可被 try/catch 捕获**的中断，正在等待的工具调用返回“已取消”（完整时序见 5.3）。

每次 `execute_code` 都新建 QuickJS 运行时，结束即销毁：没有跨调用的状态，也就没有“上一个脚本留下的变量污染下一个脚本”的问题，会话恢复、上下文压缩都不需要额外处理。QuickJS 的运行时很轻，新建的开销相对一次模型请求可以忽略。

### 4.7 开关放在哪：和计划模式一样是运行时状态

Code Mode 是运行时状态（不写进会话文件），与计划模式同一模式：`/code`、`/code off` 由运行时在本地处理（不调用模型），发出 `CodeModeChanged` 事件，TUI 状态栏显示。`--code-mode` 只是让启动时就打开（全屏界面用 `mako tui --code-mode`；直接运行 `mako` 时用 `/code`）。

为什么默认关闭：Code Mode 依赖模型稳定地写出正确的 JS 并使用发现函数，国内模型的表现还没有在真实厂商上系统验证过；默认打开会改变所有现有用户的行为。

为什么不写进会话文件：开关描述的是“这次怎么跑”，不是“对话内容”。恢复会话时沿用本次启动的设置，和计划模式、权限的处理一致。`/new` 不重置它：它更像用户偏好；而计划模式是“当前任务的状态”，所以会被重置。

## 5. 架构与数据流

### 5.1 模块关系

```text
┌──────────────────────── mako-tui ─────────────────────────┐
│ commands.rs      "/code" → runtime.submit("/code")         │
│ lib.rs           CodeModeChanged → 工具日志；状态栏读快照   │
│ conversation.rs  call_id 含 ":code:" → 缩进 "↳"            │
│ tool_output.rs   execute_code 结果 → 调用次数/日志/返回值   │
└──────────────────────────┬────────────────────────────────┘
                           │ RuntimeHandle（submit / 事件 / 快照）
┌──────────────────────────▼──────── mako-runtime ──────────┐
│ control.rs   CodeModeChanged → snapshot.code_mode          │
│ agent.rs                                                   │
│   run_inner → mode_command("/code")                        │
│   tool_definitions：隐藏 mcp__*，加入 execute_code          │
│   model_loop：execute_code → run_code                      │
│               其他工具     → execute_tool_call ◄──────┐     │
│ agent/code_mode.rs                                    │     │
│   run_code ──spawn_blocking──► run_script / execute   │     │
│      ▲    请求通道 (name, args, reply)   │ QuickJS     │     │
│      └────────────────◄──────────────────┘            │     │
│   code_call（检查后调用）───────────────────────────────┘     │
└──────────────────────────┬────────────────────────────────┘
                           │ ToolExecutor（execute / execute_approved）
┌──────────────────────────▼──────── mako-sdk ──────────────┐
│ WorkspaceTools（文件/搜索/命令）   McpTools（MCP 服务器）   │
└───────────────────────────────────────────────────────────┘
```

### 5.2 一次 `execute_code` 的完整时序

以第 1 节的例子为例（脚本里读两个文件、调一次 MCP、写一个文件）：

```text
模型        model_loop(异步)     run_code(异步)                 JS 线程(阻塞)              用户/TUI
 │ tool_call: execute_code           │                              │                          │
 │───────────►│                      │                              │                          │
 │            │ run_code(&call) ────►│                              │                          │
 │            │                      │ emit ToolStarted(c1) ───────────────────────────────────►│ ▸ execute_code
 │            │                      │ spawn_blocking ─────────────►│ 新建 Runtime / Context    │
 │            │                      │                              │ 执行 PRELUDE，再执行脚本  │
 │            │                      │◄── (read_file, args, reply)  blocking_send              │
 │            │                      │ code_call → execute_tool_call                           │
 │            │                      │   emit ToolStarted(c1:code:1) ──────────────────────────►│ ↳ read_file
 │            │                      │   执行工具；emit ToolFinished ───────────────────────────►│ ↳ ✓
 │            │                      │── reply.send(结果 JSON) ────►│ JSON.parse，继续执行      │
 │            │                      │        …… 第二个 read_file 同上 ……                       │
 │            │                      │◄── (mcp__fake__echo, ...)                                │
 │            │                      │   Approvals::request ───────────────────────────────────►│ 审批弹窗
 │            │                      │   （JS 线程阻塞等待，不计入 CPU 时间）    ◄───────────────│ 按 1 允许
 │            │                      │   执行 → ToolFinished ──────────────────────────────────►│
 │            │                      │── reply ────────────────────►│                          │
 │            │                      │        …… write_file 同样先审批 ……                       │
 │            │                      │                              │ return {...}             │
 │            │                      │                              │ __mako_done → JSON 字符串 │
 │            │                      │◄── 线程结束，发送端被丢弃，recv() 返回 None               │
 │            │                      │ worker.await → Outcome{value, logs}                     │
 │            │◄── {"ok":true,"result":{value, logs, calls}}                                     │
 │            │ 写入 tool 消息；emit ToolFinished(c1) ─────────────────────────────────────────►│ ✓ execute_code
 │◄───────────│ 下一轮请求（对话里只多 1 条调用 + 1 条结果）                                     │
```

几个值得注意的点：

- **循环何时结束**：`run_code` 的 `loop` 靠 `receiver.recv()` 返回 `None` 退出。发送端被移动进了 `__mako_call` 这个 JS 函数的闭包里；`execute` 返回时 QuickJS `Runtime` 被销毁，闭包随之析构，发送端被丢弃，通道关闭。这样不需要额外的“结束”信号。
- **借用关系**：`run_code`、`code_call`、`execute_tool_call` 都只借用 `&self`，而 `model_loop` 持有 `&mut self`。调用时 `model_loop` 把 `&mut self` 临时再借为 `&self`，脚本执行期间不修改 `Agent`，所以能编译通过。这也是 4.3 里禁止 `update_todos` 等需要 `&mut self` 的工具的技术原因之一。
- **事件顺序**：`ToolStarted(c1)` 最先发出，嵌套调用的事件夹在中间，`ToolFinished(c1)` 最后发出。TUI 按收到顺序渲染，所以嵌套调用自然出现在 `execute_code` 行下面。

### 5.3 取消时序

```text
用户按 Esc → CancellationToken.cancel()
  ├─ 若异步侧正等在 receiver.recv()：select! 的 cancelled() 分支先命中（biased），
  │   设置 abort = true，continue 回到循环
  │     ├─ JS 正在纯计算：引擎下一次调用中断回调时看到 abort → 抛不可捕获的中断 → 线程结束
  │     └─ JS 已发出新请求：code_call → execute_tool_call 发现已取消 → 立即返回 cancelled 结果，
  │        JS 收到后通常抛 ToolError；之后的计算也会被中断回调打断
  ├─ 若异步侧正在执行某个嵌套工具：execute_tool_call 内部的 select! 让工具返回“已取消”，
  │   回到循环后下一次 select! 设置 abort
  └─ 线程结束 → recv() 返回 None → worker.await
       → run_code 看到 cancellation.is_cancelled()，返回 {"ok":false,"cancelled":true,...}
       → model_loop 照常写入工具结果，然后返回 Cancelled 错误（与普通工具被取消的行为一致）
```

`select!` 分支上的 `if !abort.load(...)` 守卫很重要：取消后 `cancelled()` 会一直处于就绪状态，没有守卫的话循环会一直命中这个分支、永远轮不到 `recv()`，形成忙等。

## 6. 代码导读

### 6.1 改动清单

| 文件 | 改动 |
|---|---|
| `Cargo.toml`、`crates/mako-runtime/Cargo.toml` | 新依赖 `rquickjs = "0.11"` |
| `crates/mako-runtime/src/agent/code_mode.rs` | **新文件**，Code Mode 的全部逻辑 |
| `crates/mako-runtime/src/agent.rs` | `code_mode` 字段；`tool_definitions` 隐藏 MCP、加入 `execute_code`；`model_loop` 分发；抽出 `execute_tool_call` |
| `crates/mako-runtime/src/agent/planning.rs` | `mode_command` 识别 `/code` |
| `crates/mako-runtime/src/agent/extensions.rs` | 系统提示追加 `code_prompt()`；子代理 `code_mode: false` |
| `crates/mako-runtime/src/events.rs` | `ProgressEvent::CodeModeChanged`；`RuntimeSnapshot.code_mode` |
| `crates/mako-runtime/src/control.rs` | 初始快照带上 `code_mode`；收到事件时更新快照 |
| `crates/mako-runtime/src/lib.rs` | 导出 `CODE_CALL_MARK` 供 TUI 判断嵌套调用 |
| `apps/mako/src/main.rs` | `--code-mode` 参数；`chat` 模式帮助文字 |
| `crates/mako-tui/src/commands.rs` | `/code` 命令、帮助文字 |
| `crates/mako-tui/src/lib.rs` | 状态栏“Code Mode”、事件日志 |
| `crates/mako-tui/src/conversation.rs` | 嵌套调用缩进；`execute_code` 行显示脚本第一行 |
| `crates/mako-tui/src/tool_output.rs` | `execute_code` 结果的展开详情 |
| `crates/mako-runtime/tests/code_mode.rs` | 6 个集成测试 |
| `scripts/acceptance_code_mode.py` | PTY 验收 |

### 6.2 开关：`/code` 是怎么生效的

1. TUI 输入 `/code` → `commands::execute` 校验参数只能是空、`on`、`off`，然后 `runtime.submit("/code")`。为什么不直接在 TUI 里改状态：状态在运行时的 `Agent` 里，TUI 只是一个宿主；`chat`、`serve` 等其他宿主也要能用同样的命令。
2. 运行时 `Agent::run_inner` 第一件事调用 `mode_command`（`agent/planning.rs`），它看到 `/code` 前缀就调用 `code_command`（`agent/code_mode.rs`）。`command_args` 要求命令后面是空白或结尾，保证 `/codex` 这样的文字不会被误认。
3. `code_command` 修改 `self.code_mode`，状态真正变化时才发出 `ProgressEvent::CodeModeChanged`，返回 `ModeCommand::Reply(提示文字)`——这一轮**不调用模型**。
4. `control.rs` 的 `Inner::emit` 看到这个事件，更新 `snapshot.code_mode`；TUI 每帧读快照画状态栏。启动参数 `--code-mode` 则在 `build_agent` 里直接调用 `set_code_mode(true)`（不发事件），`RuntimeHandle::build` 把它写进初始快照。

为什么状态栏读快照而不是像计划模式那样由 TUI 自己记事件：启动参数打开时没有事件，只有快照能反映初始状态。

### 6.3 模型看到什么：`tool_definitions` 与系统提示

`Agent::tool_definitions`（`agent.rs`）按顺序组装每次请求的工具列表：

1. 宿主工具（交互模式用 `approval_definitions`，包含需要审批的写工具和 MCP 工具）；
2. 子代理白名单过滤；
3. 扩展工具（技能、子代理）和 `view_image`；
4. 计划模式过滤；
5. **新增**：`code_mode_active()` 时删除所有 `mcp__` 开头的定义，追加 `code_definition()`；
6. 待办、计划工具。

`code_mode_active()` = `code_mode && depth == 0`，子代理（`depth > 0`）永远不进入 Code Mode。

`code_definition()` 生成 `execute_code` 的 schema：说明文字讲清楚 API、错误约定、审批规则和限制，后面附 MCP 目录。目录来自 `code_catalog()`，即“脚本可以调用的工具”：宿主工具列表减去 `FORBIDDEN` 和计划模式禁止的工具。`code_catalog()` 同时用于三处——目录文字、`mako.listTools/describe` 的数据、`code_call` 的“工具是否存在”检查——保证三者一致。

系统提示由 `refresh_system`（`agent/extensions.rs`）每次运行前重建，末尾追加 `code_prompt()`：Code Mode 打开时是一段 `CODE MODE IS ACTIVE ...` 的指引，告诉模型什么时候该用脚本、什么时候直接调用工具。

### 6.4 分发：`model_loop` 与 `execute_tool_call`

重构前，`model_loop` 里处理单个工具调用的是一段约 100 行的内联代码。重构后：

```rust
let result = if cancellation.is_cancelled() {
    cancelled_tool_result()
} else if extension && self.depth == 0 {
    /* activate_skill / run_subagent：需要 &mut self，仍留在 model_loop */
} else if name == code_mode::CODE_TOOL && self.code_mode_active() {
    self.run_code(&call, cancellation, emit).await
} else {
    self.execute_tool_call(&call, cancellation, emit).await
};
```

`execute_tool_call(&self, call, cancellation, emit) -> Value` 就是原来的内联逻辑，行为不变：

1. 子代理白名单检查；
2. 交互模式下 `prepare_change`（为写文件准备 diff 和 `/undo` 记录）；
3. 需要权限的工具走 `Approvals::request`（弹审批、等用户、可被取消）；
4. 依次判断取消 / 不在白名单 / 被拒绝 / 准备失败，否则发 `ToolStarted` 并执行（执行本身也和取消 `select!`）。

注意 `ToolFinished` 由调用方发出（`model_loop` 或 `code_call`），因为调用方还要把结果写进会话或送回脚本。关闭 Code Mode 时，即使模型硬调用 `execute_code`，也会走 `execute_tool_call` 得到普通的“未知工具”错误，不会运行脚本。

### 6.5 `run_code`：异步侧

```text
run_code
 ├─ emit ToolStarted（让 TUI 先显示 execute_code 行）
 ├─ parse_code：参数必须是 {"code": 非空字符串, ≤ 100 KB}
 ├─ code_catalog → names（HashSet）和 catalog JSON 字符串
 ├─ 建请求通道 (sender, receiver) 与 abort 标志
 ├─ spawn_blocking(run_script(code, catalog, sender, abort))
 ├─ loop：select! { 取消 → 设 abort；recv → Some(请求) / None(结束) }
 │    └─ 请求：code_call(...) → 记录 calls → reply.send(结果)
 ├─ worker.await → Outcome { value: Result<String, String>, logs }
 └─ 组装返回：取消 / 成功（value 解析，超长则截断）/ 失败（error）
```

返回给模型的结构（也是写进会话的 tool 消息）：

```json
{"ok":true,"result":{"value":{"counts":{"src/a.rs":1}},"logs":"...","calls":[{"tool":"read_file","ok":true}]}}
{"ok":false,"error":"ReferenceError: x is not defined\n    at <eval> (eval_script:1)","logs":"...","calls":[]}
```

`calls` 让模型知道脚本实际调用了哪些工具、哪些失败，便于它解释结果或修正脚本。

### 6.6 `code_call`：每次嵌套调用的检查顺序

```text
第 n 次调用 name(args)
 1. n > 50                           → 错误“单个脚本最多调用 50 次工具”
 2. name ∈ FORBIDDEN                 → 错误“不能在 execute_code 中调用，请直接调用”
 3. 计划模式禁止                      → denied“计划模式只允许只读工具”
 4. name ∉ code_catalog              → 错误“未知或当前不可用的工具，用 mako.listTools() 查看”
 5. 本脚本已有拒绝，且该工具需要权限  → denied“用户已拒绝过操作，后续需要权限的调用一律拒绝”
 6. 否则构造 ToolCall{id: "父ID:code:n"} → execute_tool_call（白名单、审批、执行）
 → 若结果 denied = true，记下“本脚本已有拒绝”
 → emit ToolFinished
```

为什么第 3 步要在第 4 步之前：计划模式下写工具不在目录里，如果先检查目录，模型会得到“未知工具”这种误导性的错误，而不是“计划模式不允许”。

为什么第 5 步只拦“需要权限的工具”：用户拒绝的是写文件或执行命令，脚本继续读文件、整理已有结果再返回是合理的。

### 6.7 `run_script` / `execute`：JS 线程侧

`execute` 是整个功能最底层的函数，按顺序做：

1. **建运行时**：`Runtime::new()`，设置 `set_memory_limit(64 MiB)`、`set_max_stack_size(1 MiB)`。
2. **装中断回调** `set_interrupt_handler`：QuickJS 在执行字节码时用一个计数器（源码里 `JS_INTERRUPT_COUNTER_INIT = 10000`）周期性调用它，返回 `true` 就让当前执行抛出不可捕获的中断。回调里先看 `abort`（用户取消），再算 `墙钟 − 宿主等待时间 > 30 秒`（超时，同时置 `timed_out` 便于事后区分原因）。
3. **建上下文** `Context::full`（代码里为避免名字冲突写作 `JsContext`）：加载全部 ES 内建对象（`JSON`、`Promise`、`Proxy`、`RegExp` 等），但**不加载** quickjs-libc 的 `std`/`os` 模块，所以没有 `print`、文件、`setTimeout`。
4. **注册三个全局量**：
   - `__mako_call(name, argsJson) -> String`：Rust 闭包。记开始时间 → `sender.blocking_send((name, args, reply))` → `response.recv()` 阻塞等结果 → 累加等待时间 → 返回结果 JSON 字符串。发送或接收失败（异步侧已经结束）就返回“已取消”。
   - `__mako_log(line)`：追加到共享的 `logs` 字符串，超过 20 000 字符截断并标注。
   - `__mako_catalog`：工具目录的 JSON 字符串。
5. **执行 PRELUDE**（见 6.8），把原始宿主函数包装成友好的 API，并删除原始全局名。
6. **执行用户脚本**：拼成
   ```js
   (async () => { try { return __mako_done(await (async () => { 用户代码
   })()); } catch (e) { return __mako_fail(e); } })()
   ```
   用户代码紧跟在第 1 行，所以报错的行号与模型写的代码一致（只有第 1 行的列号有偏移）。`eval` 得到一个 Promise。
7. **等 Promise 结束** `promise.finish()`：它会循环执行 QuickJS 的作业队列（微任务）直到 Promise 落定。因为工具调用是同步的，所有 `await` 都只涉及已完成的值，作业队列总能跑完。如果脚本 `await` 一个永远不会完成的 Promise（沙箱里没有定时器和 I/O，不可能有人去 resolve 它），`finish` 会报 “dead lock”，我们翻译成“脚本在等待一个永远不会完成的 Promise”。
8. **解读结果**：`__mako_done` / `__mako_fail` 都返回 JSON 字符串 `{ok, value | error}`；语法错误、不可捕获的中断等则作为 Rust 侧的 `CaughtError` 返回，由 `describe()` 读出异常的 `name`、`message`、`stack` 格式化为 `SyntaxError: ...` 加堆栈。最后按 `abort` → `timed_out` → 内存不足 → 其他 的顺序给出错误文字。

为什么返回值要在 JS 里先 `JSON.stringify` 成字符串再交给 Rust：JS 值不能离开 `ctx.with` 的作用域（见第 7 节）；在 JS 里序列化还能顺带处理 `undefined`（变成 `null`）、函数（`JSON.stringify` 返回 `undefined`，变成 `null`）、循环引用（抛错后退化为 `String(v)`）等边界情况。

### 6.8 PRELUDE：给脚本的 API

PRELUDE 是一段立即执行的 JS（`code_mode.rs` 顶部的 `PRELUDE` 常量），它：

1. 把 `__mako_call`、`__mako_log`、`__mako_catalog` 读进闭包变量，再从全局删掉，脚本看不到底层接口；
2. 定义 `class ToolError extends Error`，带 `tool`、`denied`、`cancelled` 字段；
3. 定义 `invoke(name, args)`：`JSON.stringify(args)` → `__mako_call` → `JSON.parse` → `ok` 为真返回 `result`，否则抛 `ToolError`；
4. `globalThis.tools = new Proxy({}, { get: (_, name) => args => invoke(name, args) })`：任何属性名都变成调用同名工具的函数，所以 `tools.mcp__github__search_issues(...)` 不需要预先为每个工具生成函数；
5. `mako = { call, listTools, describe }`（冻结对象，防止脚本意外覆盖）；
6. `console.log/info/debug/warn/error`：参数里字符串原样、其他值 `JSON.stringify(v, null, 2)`，用空格连接后交给 `__mako_log`；
7. `__mako_done` / `__mako_fail`：6.7 第 8 步用到的结果包装。

为什么用 `Proxy` 而不是按目录生成函数：目录可能有上百个 MCP 工具，生成函数没有意义；`Proxy` 让任何名字都能“调用”，由 Rust 侧 `code_call` 统一给出“未知工具”的错误和提示。

### 6.9 TUI 展示

- `conversation.rs` 的 `ToolEntry::started` 取 `args["code"]` 的第一行非空文字作为 `execute_code` 行的摘要（例如 `▸ ✓ execute_code · const counts = {};`）。
- `ToolEntry::header` 发现 `call_id` 含 `mako_runtime::CODE_CALL_MARK`（`":code:"`）时在行首加 `  ↳ `。为什么用 `":code:"` 而不是 `"."`：模型厂商生成的调用 ID 格式不受我们控制，`.` 可能出现在正常 ID 里，`:code:` 几乎不可能。
- `tool_output.rs` 的 `code_text`：Ctrl+O 展开 `execute_code` 时显示“脚本调用工具 N 次”、日志、返回值（成功）或错误（失败）。

真实二进制在验收中的显示：

```text
▸ ✓ execute_code · const counts = {};
  ↳ ▸ ✓ read_file · src/a.rs
  ↳ ▸ ✓ read_file · src/b.rs
  ↳ ▸ ✓ mcp__fake__echo
  ↳ ▸ ✓ write_file · summary.txt
```

## 7. 背景知识：QuickJS 与 rquickjs

| 概念 | 说明 | 在本功能中 |
|---|---|---|
| `Runtime` | 一个 JS 堆和垃圾回收器，持有内存上限、中断回调、作业队列 | 每次 `execute_code` 新建一个，结束销毁 |
| `Context` | 一个“全局环境”（全局对象、内建对象），属于某个 `Runtime` | `Context::full`：全部内建对象，无 I/O 模块 |
| `ctx.with(\|ctx\| ...)` | rquickjs 用闭包限定 JS 值的生命周期：JS 值只能在闭包内使用，不能逃逸 | 所有 JS 操作都在一个 `with` 里完成，结果转成 Rust `String` 带出 |
| `Function::new(ctx, rust闭包)` | 把 Rust 闭包注册为 JS 函数，参数和返回值自动转换（`String` ↔ JS 字符串） | `__mako_call`、`__mako_log` |
| 作业队列（job queue） | Promise 的 `then` 回调、`await` 之后的代码都是“作业”，要有人执行它们才会继续 | `Promise::finish()` 内部循环执行作业直到 Promise 落定 |
| 中断回调 | 引擎周期性调用；返回 `true` 抛出不可捕获的中断 | 超时与取消 |
| `CatchResultExt::catch` | 把 `rquickjs::Error::Exception` 转成携带 JS 异常对象的 `CaughtError` | 读取异常的 `name`、`message`、`stack` |

开发中踩过的坑：

1. 在 `ctx.with` 闭包里调用 `runtime.execute_pending_job()` 会因为 rquickjs 内部的 `RefCell` 已被借用而 panic（“already borrowed”）。正确做法是用 `Promise::finish()`，它在内部安全地驱动作业队列。
2. `use rquickjs::Context` 会遮蔽 `anyhow::Context` trait，导致同文件里的 `.context("...")` 找不到方法，所以代码里写成 `Context as JsContext`。
3. `CaughtError` 的 `Display` 只输出 `Error: 消息`，丢了 `SyntaxError` 这样的类型名，模型难以判断错误性质，所以 `describe()` 手动读取异常对象的 `name` 属性。

## 8. 接口

`execute_code` 参数：`{ "code": string }`，结果见 6.5。

脚本可用的全局对象：

| 名称 | 说明 |
|---|---|
| `tools.<name>(args)` | 调用任意可用工具，返回结果；失败抛 `ToolError` |
| `mako.call(name, args)` | 同上，名字可以是变量 |
| `mako.listTools(query?)` | `[{name, description}]`，按名字或简介不区分大小写匹配 |
| `mako.describe(name)` | `{name, description, parameters}` |
| `console.log/info/debug/warn/error` | 写入 `logs`（warn / error 带前缀） |
| `ToolError` | 工具失败时抛出的错误类 |

运行时协议（`serve` 的 JSONL 接口同样可见）：

- `ProgressEvent::CodeModeChanged { enabled }`
- `RuntimeSnapshot.code_mode: bool`（`#[serde(default)]`，旧客户端不受影响）
- 嵌套调用的 `ToolStarted` / `ToolFinished` 事件，`call_id` 形如 `call_abc:code:3`

命令行：所有带 `RunOptions` 的子命令新增 `--code-mode`。

## 9. 测试与验证

### 9.1 测试地图

| 测试 | 覆盖什么 |
|---|---|
| `script_batches_tool_calls_and_returns_only_its_result` | 循环读文件、`mako.call` 调 MCP、日志；直接工具列表不含 MCP、`execute_code` 说明含目录、系统提示含指引；会话只多 2 条消息；嵌套调用事件 ID 与顺序 |
| `tool_errors_throw_and_script_errors_are_reported` | 工具失败抛 `ToolError` 可被捕获；语法错误、引用错误；禁止工具；未知工具；日志与返回值截断；第 51 次调用被拒；`mako.describe`；永远不完成的 Promise |
| `code_command_toggles_and_off_restores_direct_mcp_tools` | `/code`、`/code off` 的回复与事件；关闭后 MCP 工具恢复直接暴露、`execute_code` 消失 |
| `plan_mode_refuses_writes_inside_scripts` | 计划模式下脚本里的写操作被拒绝且文件未写入 |
| `cancellation_interrupts_a_busy_script` | `while(true){}` 在取消后迅速中止（断言 5 秒内）并返回 `Cancelled` |
| `each_write_in_a_script_is_approved_and_a_denial_stops_later_writes` | 通过 `RuntimeHandle` 走真实审批：第一次写允许、第二次拒绝、第三次不再弹窗直接拒绝 |
| `scripts/acceptance_code_mode.py` | 真实 release 二进制 + 本地模拟模型 + fake MCP 服务器的端到端 PTY 验收 |

测试里的 `FakeMcp` 是一个包了 `WorkspaceTools` 的 `ToolExecutor`，额外提供一个 `mcp__fake__echo`，并把 `prepare_change` / `execute_approved` 转发给内层，这样不需要启动真正的 MCP 进程也能测审批路径。PTY 验收则使用仓库里已有的真 MCP 测试服务器 `crates/mako-sdk/tests/fixtures/mcp_server.py`。

### 9.2 实际结果（2026-12-13，Linux）

- `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings` 全部通过。
- `crates/mako-runtime/tests/code_mode.rs` 6 个用例通过。
- `scripts/acceptance_code_mode.py` 通过（3 次模拟模型请求）：`/code` 不调用模型、状态栏显示 Code Mode、脚本循环读文件、`mako.describe`、脚本里的 MCP 调用和写文件各自弹出审批、只有脚本结果进入对话、`/code off` 后 MCP 工具恢复直接暴露。回归：planning / approvals / mcp / workbench / folding 五个 PTY 验收脚本通过。
- release 二进制 12.2 MB → 13.3 MB（+1.1 MB）。

本地复现：

```bash
cargo test -p mako-runtime --test code_mode
cargo build --release
python3 -m venv work/qa-venv && work/qa-venv/bin/pip install pyte
work/qa-venv/bin/python scripts/acceptance_code_mode.py --binary target/release/mako
# 终端截图（.txt/.ansi）与模型请求记录在 work/code-mode-acceptance/
```

## 10. 扩展指南

- **给脚本加一个新的辅助函数**（例如 `mako.readJson(path)`）：在 `PRELUDE` 的 `mako` 对象里用 `invoke` 实现即可，不需要改 Rust；它仍然走工具调用和审批。
- **允许脚本调用一个新工具**：只要它出现在宿主的 `definitions()` / `approval_definitions()` 里且不在 `FORBIDDEN` 中，脚本就自动可用。
- **调整限制**：修改 `code_mode.rs` 顶部的常量；如果要让用户配置，建议放进 `Config` 并在构建 `Agent` 时传入，而不是做成全局变量。
- **支持子代理**：需要去掉 `code_mode_active()` 里的 `depth == 0`，并让 `code_catalog` 按子代理的 `allowed_tools` 白名单过滤（当前 `execute_tool_call` 会检查白名单，但目录本身没有过滤）。

## 11. 风险与后续

- **模型能力**：Qwen / DeepSeek 等模型写 JS 的稳定性需要真实厂商冒烟（`scripts/smoke_real_model.py` 后续可加 Code Mode 用例）。
- **二进制体积**：增加约 1.1 MB。
- **CPU 时间是近似值**：用“墙钟 − 等待工具时间”估算，机器繁忙时会略偏大，偏向更早中止，可以接受。
- 后续可选：脚本内并发调用只读工具；把 Code Mode 写入用户配置；子代理支持；升级 MSRV 后跟进新版 `rquickjs`。
