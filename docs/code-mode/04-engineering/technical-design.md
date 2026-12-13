# Code Mode（写代码调用工具）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v0.1 | 2026-12-13 | 初版：`execute_code` 工具、内嵌 QuickJS、工具桥接与审批复用、MCP 工具按需发现、`/code` 开关与 `--code-mode` |

## 1. 结论

打开 Code Mode 后，模型多了一个 `execute_code` 工具：它写一段 JavaScript，在 Mako 进程内的 QuickJS 沙箱里运行，脚本通过 `await tools.read_file({path})`、`await tools.mcp__github__search_issues({...})` 这样的调用使用 Mako 的全部工具。一次脚本可以完成“循环读 20 个文件、过滤、汇总”“连续调用三个 MCP 工具并拼接结果”这类原本需要很多轮模型调用的工作，中间结果留在脚本里，只把 `return` 的结果和 `console.log` 输出交回模型。

- **开关**：TUI 里 `/code` 打开、`/code off` 关闭；启动参数 `--code-mode` 让 `tui` / `run` 一开始就打开。状态栏显示“Code Mode”。默认关闭。
- **MCP 工具改为按需发现**：Code Mode 下 MCP 工具不再逐个塞进每次请求的工具定义，只在 `execute_code` 的说明里列出名字和一句话简介，脚本里用 `mako.describe(name)` 查参数，用 `mako.listTools(query)` 搜索。内置工作区工具（读写文件、搜索、命令）保持直接可调用。
- **安全边界不变**：脚本本身不能访问文件、网络、进程或环境变量；它能做的事情只有调用工具，而每一次工具调用都走和普通工具调用完全相同的路径：权限检查、交互审批（用户看到的是具体那一次 `write_file` / `run_command`）、文件改动记录（`/undo` 可撤销）、计划模式拦截。

## 2. 背景与问题

Mako 0.7 已经支持 MCP。接入几个 MCP 服务器后有两个问题：

1. **工具定义吃上下文**：每个 MCP 工具的 JSON Schema 都会随每一次请求发送。几个服务器加起来几十个工具、上万 token，而一次任务往往只用其中一两个。
2. **中间结果绕模型一圈**：“列出所有 TODO 注释所在文件，逐个读取，统计每个模块的数量”需要模型一轮一轮地调用工具，每个中间结果都写进对话，既慢又占上下文。

goose（v1.17 起）、Cloudflare 的 Code Mode 和 Anthropic 的 “code execution with MCP” 都给出了同一个答案：让模型写代码调用工具。模型擅长写代码，而循环、过滤、拼接这些逻辑放在代码里执行比放在对话里便宜得多。goose 的公开实验在一次修 bug 任务上省了约 30% token。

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
| A. 调用用户机器上的 `node` / `deno` / `python` | 用户不一定装了，版本不可控；Windows 上路径和编码问题多；外部进程天然能访问文件和网络，等于绕过审批，要再做一层沙箱 |
| B. 内嵌 Boa（纯 Rust JS 引擎） | 不需要 C 编译器，但编译体积和编译时间明显更大，执行速度慢，ES 兼容性不如 QuickJS |
| C. 内嵌 WebAssembly 运行时（wasmtime）跑 Python/JS | 二进制增加十几 MB，复杂度过高 |
| **D. 内嵌 QuickJS（`rquickjs` 0.11，选用）** | 引擎约 1 MB；完整 ES2023（含 async/await）；没有加载 quickjs-libc 的 `std`/`os` 模块时**没有任何 I/O 能力**，天然是沙箱；支持内存上限和中断回调，可以做超时与取消 |

为什么是 JavaScript：模型写 JS 的能力最好、语法错误率低，JSON 是原生类型，工具参数和结果无需转换。

为什么锁定 `rquickjs` 0.11：工作区 `rust-version = 1.85`，`rquickjs` 0.12 起要求 1.87。0.11 功能已满足需要，升级 MSRV 不在这次改动范围。QuickJS 需要 C 编译器构建，五个发布目标（Linux/macOS/Windows MSVC）的 CI 镜像都自带。

### 4.2 工具怎么桥接：同步宿主函数 + 通道，执行仍在异步运行时

QuickJS 运行在 `spawn_blocking` 的线程里。脚本调用 `tools.x(args)` 时，宿主函数把 `(name, argsJson)` 发到一个通道，然后**阻塞等待**结果；运行时的异步一侧收到请求，按普通工具调用的完整流程执行（见 4.3），把结果送回。

| 方案 | 问题 |
|---|---|
| A. 在 JS 里用真正的异步 Promise，由 Rust future 驱动（rquickjs `AsyncRuntime`） | 引擎和 tokio 运行时交织，取消、审批等待、`!Send` 的 JS 值跨 await 都很难处理；收益只是脚本里可以并发调用工具，而审批本来就是串行的 |
| **B. 同步阻塞调用（选用）** | 实现简单可靠：JS 线程只做计算，所有副作用在原有的异步路径上执行；`tools.x()` 直接返回结果值。模型写 `await tools.x()`（对普通值 await 照常可用）、`Promise.all([...])` 或直接 `tools.x()` 都能得到正确结果，不会出现“忘了 await 拿到 Promise”的错误 |

脚本整体包在 `(async () => { ... })()` 里执行，所以模型可以直接写 `await` 和 `return`。

### 4.3 每一次嵌套调用都走原来的权限与审批路径

把 `model_loop` 中“单个工具调用”的处理（白名单、计划模式拦截、准备文件改动、交互审批、执行、记录 `/undo`、发出 `ToolStarted/ToolFinished` 事件）抽成 `Agent::execute_tool_call`，模型直接调用和脚本调用共用它。因此：

- 审批弹窗里显示的是脚本里那一次具体调用（例如 `write_file src/a.rs` 的 diff），而不是一整段脚本。让用户审批整段脚本看似省事，但用户无法从代码里可靠判断会改什么，等于给了模型一张空白支票。
- “总是允许”的会话授权、`--allow-write` 等启动参数对脚本同样生效。
- 计划模式下仍可用 `execute_code` 做只读分析，脚本里的写操作会被拒绝。
- 用户拒绝一次之后，同一个脚本里后续所有需要权限的调用直接拒绝，并且错误抛回脚本。这对应普通模式下“被拒绝后不要重试或绕过”的规则——脚本不能在一个循环里反复弹审批。
- TUI 中嵌套调用像普通工具一样显示，缩进在 `execute_code` 行下方（`↳`，调用 ID 为 `父ID:code:序号`），用户能看到脚本实际做了什么、哪一步失败。

脚本里**不能**调用：`execute_code`（不递归）、`update_todos`、`present_plan`、`run_subagent`、`activate_skill`、`view_image`。这些工具会改变对话本身的结构（待办、计划、子任务、技能、图片消息），只有放在对话层面才有意义。

### 4.4 工具失败如何呈现给脚本：抛异常

`tools.x()` 成功时返回工具结果的 `result` 字段（读文件就是文件内容对象），失败、被拒绝、被取消时抛出 `ToolError`（带 `tool`、`denied`、`cancelled` 字段）。

如果返回 `{ok:false}` 对象，模型写的脚本经常不检查就继续用，最后把错误伪装成了“结果为空”。异常默认会中止脚本并出现在返回给模型的 `error` 里，模型需要容错时自己写 `try/catch`。

### 4.5 MCP 工具按需发现

Code Mode 下：

- 请求里的工具定义 = 内置工作区工具 + `execute_code` + 规划/扩展工具；**MCP 工具不再逐个列出**。
- `execute_code` 的说明里附一份目录：每个 MCP 工具一行 `名字 — 简介前 80 个字符`（最多 200 行），模型知道有什么。
- 脚本中 `mako.describe("mcp__x__y")` 返回完整参数 schema，`mako.listTools("关键词")` 按名字/简介搜索所有可用工具。

为什么内置工具仍然直接暴露：它们数量少（约 10 个）、定义短，而且是 coding agent 最高频的动作；直接调用时 TUI 能显示 diff 审批、工具详情折叠等专门的交互。全部藏进代码里会让简单任务（读一个文件）也必须写脚本，goose 的作者也指出 Code Mode 对单次简单调用更慢。

### 4.6 资源限制与取消

| 限制 | 取值 | 理由 |
|---|---|---|
| 脚本 CPU 时间 | 30 秒（不含等待工具结果和审批的时间） | 防止死循环；工具本身有自己的超时（命令 `timeout_secs`），用户审批可能要几分钟，不能算进来 |
| 单次脚本工具调用数 | 50 | 防止脚本里写出失控循环反复执行命令 |
| 内存 | 64 MiB，栈 1 MiB | 防止脚本撑爆宿主进程 |
| `console.log` 输出 | 20 000 字符，超出截断并注明 | 结果要回到上下文，过大会触发压缩 |
| `return` 结果 | JSON 序列化后 20 000 字符，超出截断 | 同上 |

Esc / Ctrl+C 取消时：中断回调立即让 JS 抛出不可捕获的中断，正在等待的工具调用返回“已取消”。每次 `execute_code` 都新建 QuickJS 运行时，结束即销毁：没有跨调用的状态，也就没有“上一个脚本留下的变量污染下一个脚本”的问题，会话恢复、上下文压缩都不需要额外处理。

### 4.7 开关放在哪：和计划模式一样是运行时状态

Code Mode 是运行时状态（不写进会话文件），与计划模式同一模式：`/code`、`/code off` 由运行时在本地处理（不调用模型），发出 `CodeModeChanged` 事件，TUI 状态栏显示。`--code-mode` 只是让启动时就打开（全屏界面用 `mako tui --code-mode`；直接运行 `mako` 时用 `/code`）。默认关闭的原因：Code Mode 依赖模型稳定地写出正确的 JS 并使用发现函数，国内模型的表现还没有在真实厂商上系统验证过；默认打开会改变所有现有用户的行为。

## 5. 接口

`execute_code` 参数：`{ "code": string }`，结果：

```json
{"ok": true, "result": {"value": <return 的值>, "logs": "console 输出", "calls": [{"tool":"read_file","ok":true}]}}
{"ok": false, "error": "ReferenceError: x is not defined at line 3", "logs": "...", "calls": [...]}
```

脚本可用的全局对象：

| 名称 | 说明 |
|---|---|
| `tools.<name>(args)` | 调用任意可用工具，返回结果；失败抛 `ToolError` |
| `mako.call(name, args)` | 同上，名字可以是变量 |
| `mako.listTools(query?)` | `[{name, description}]` |
| `mako.describe(name)` | `{name, description, parameters}` |
| `console.log/info/warn/error` | 写入 `logs` |

## 6. 测试与验证

实际结果（2026-12-13，Linux）：

- `cargo test --workspace`、`cargo clippy --workspace --all-targets -- -D warnings` 全部通过。
- `crates/mako-runtime/tests/code_mode.rs` 6 个用例通过。
- `scripts/acceptance_code_mode.py` 通过（3 次模拟模型请求）：`/code` 不调用模型、状态栏显示 Code Mode、脚本循环读文件、`mako.describe`、脚本里的 MCP 调用和写文件各自弹出审批、只有脚本结果进入对话、`/code off` 后 MCP 工具恢复直接暴露。回归：planning / approvals / mcp / workbench / folding 五个 PTY 验收脚本通过。
- release 二进制 12.2 MB → 13.3 MB（+1.1 MB）。`rquickjs-sys` 0.11 自带 Linux/macOS/Windows（x86_64、aarch64）预生成绑定，五个发布目标无需 bindgen。

覆盖范围：

- 单元测试（`mako-runtime`）：脚本返回值与日志、工具桥接、失败抛异常、拒绝后同脚本后续调用被拒绝、计划模式下写操作被拒绝、死循环超时、调用数上限、禁止工具、MCP 工具从定义中移除且仍可从脚本调用、`/code` 开关事件。
- PTY 验收脚本 `scripts/acceptance_code_mode.py`：用模拟 OpenAI 兼容 SSE 的本地服务器驱动真实 `mako` 二进制，验证 `/code` 状态栏、脚本内写文件弹出审批、批准后文件写入、最终回答。

## 7. 风险与后续

- **模型能力**：Qwen / DeepSeek 等模型写 JS 的稳定性需要真实厂商冒烟（`scripts/smoke_real_model.py` 后续可加 Code Mode 用例）。
- **二进制体积**：增加约 1.1 MB。
- 后续可选：脚本内并发调用只读工具；把 Code Mode 写入用户配置；子代理支持。
