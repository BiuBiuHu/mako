# 工作区工具（文件读写、Shell、路径安全）：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版：按 0.7.0 main 分支代码补写，覆盖 `ToolExecutor` 契约、内置工具、路径校验、原子写入、命令执行与进程清理 |

> `grep` / `glob` 的设计见 [grep/glob 技术方案](../../grep-glob/04-engineering/technical-design.md)；MCP 工具见 [MCP 技术方案](../../mcp/04-engineering/technical-design.md)；审批见 [交互审批技术方案](../../interactive-approvals/04-engineering/technical-design.md)。本文讲工具层的“地基”。

## 1. 一句话结论

模型能做的一切都通过 `ToolExecutor` trait（`crates/mako-sdk/src/tools.rs`）完成。默认实现 `WorkspaceTools` 提供 `list_files`、`read_file`、`grep`、`glob`、`write_file`、`edit_file`、`run_command`，所有路径都要经过 `resolve_in` 校验（只能指向工作区内：相对路径，或以工作区根开头的绝对路径；不能含 `..`、不能经过符号链接、不能写 `.git`），写文件用“临时文件 + rename”原子替换，命令在独立进程组/Windows Job 中运行，超时或取消时整组杀掉；正常结束时，已经把输出重定向走的后台任务会被保留（`nohup make > build.log 2>&1 &`）。**这不是操作系统沙箱**：`run_command` 本身就是完整的用户权限，路径校验防的是模型“手滑”和提示注入，而不是恶意代码。

## 2. 要解决的问题

1. 模型给出的路径不可信：可能是指向工作区外的绝对路径、`../../etc/passwd`、指向外部的符号链接、大小写变体的 `.GIT/config`。
2. 写文件不能留下半截文件：进程崩溃、磁盘满、并发读取时都要保证文件要么是旧内容要么是新内容。
3. 编辑要精确：模型经常凭记忆给出“旧文本”，如果它出现多次或不存在，静默替换会改错地方。
4. 命令会派生子进程：`npm run dev &`、测试框架拉起的 worker。超时或取消时只杀 shell 会留下孤儿进程，还会让读输出的管道一直不结束。
5. 输出要有界：一次 `cat` 大日志不能把上下文撑爆。
6. Runtime 不应绑定这套实现：GUI 或嵌入方可能要换成自己的工具集。

## 3. `ToolExecutor` 契约

```rust
#[async_trait]
pub trait ToolExecutor: Send + Sync {
    fn root(&self) -> &Path;                       // 工作区根
    fn permissions(&self) -> Permissions;          // 启动时预授权 write/shell/mcp
    fn definitions(&self) -> Vec<Value>;           // 发给模型的工具 JSON Schema（按权限过滤）
    async fn execute(&self, name, arguments) -> Value;               // 必须实现
    fn required_permission(&self, name) -> Option<PermissionKind> { None }   // 需要审批的能力
    fn approval_definitions(&self) -> Vec<Value> { self.definitions() }      // 交互模式下暴露的全部工具
    fn prepare_change(&self, name, arguments) -> Result<Option<FileChange>> { Ok(None) } // 撤销用
    async fn execute_approved(&self, name, arguments) -> Value { self.execute(..) }      // 审批通过后执行
    async fn prepare(&self) {}                     // 每次运行前等待（MCP 连接）
    fn mcp(&self) -> Option<Arc<McpHub>> { None }
}
```

几个关键点：

- **只有 `execute` 是必须的**，其余都有默认实现。自定义工具集可以只实现最小功能，不支持审批和撤销。
- **两套定义**：非交互模式（`run --allow-write`）下模型只看到被授权的工具，没授权的根本不出现在列表里；交互模式（TUI）下用 `approval_definitions` 暴露全部工具，调用时再由用户审批。为什么不在非交互模式也暴露？因为没有人能回答审批，模型调用了只会被拒绝，白白浪费一轮。
- **`execute_approved` 是唯一的提权入口**：`WorkspaceTools` 的实现是复制一份自身、只临时授予这一种能力，然后执行。路径校验等其它检查**照常进行**，审批只是打开了权限开关，不会跳过安全检查。
- 工具结果统一为 `{"ok": true, "result": ...}` 或 `{"ok": false, "error": "..."}`，错误信息截断到 2000 字节。
- 参数用带 `#[serde(deny_unknown_fields)]` 的结构体解析：模型多传一个字段就报错，比静默忽略更容易让模型自我纠正。

`McpTools`（`crates/mako-sdk/src/mcp/mod.rs`）也实现了这个 trait：它包装 `WorkspaceTools`，把 `mcp__SERVER__TOOL` 形式的调用转给 MCP 服务器，其它转给内层。这是装饰器模式，Runtime 完全不知道 MCP 的存在。

## 4. 路径校验：`resolve_in`

位置：`crates/mako-sdk/src/tools.rs` → `pub fn resolve_in(root, path, writing)`

```text
1. 绝对路径           → 以 root 开头？去掉 root 前缀，按相对路径继续
                          否则拒绝（提示改用 run_command）
2. 逐个路径分量处理：
   .                   → 跳过
   ..、根、前缀(C:)    → 拒绝
   普通分量             → (写入时) 是 .git 变体？拒绝
                          拼接到 result
                          symlink_metadata(result) 是符号链接？拒绝
                          不存在？允许（新建文件）
3. 最终 result 必须以 root 开头
```

`root` 在 `WorkspaceTools::new` 里已经 `canonicalize()`，所以它自身是真实路径。

**为什么接受工作区内的绝对路径？**（2026-12，Terminal-Bench 评测发现，见 [复盘 06](../../articles/06-terminal-bench-long-commands.md)）题目说明和命令输出里写的都是 `/app/src/x.c` 这种绝对路径，模型会照抄过来。以前一律拒绝，模型每次都要多浪费一轮，有时还会干脆放弃文件工具，改用 `cat`/`sed` 去改文件，结果绕开了 `edit_file` 的唯一匹配保护。工作区内的绝对路径和对应的相对路径指向同一个文件，接受它不会扩大可访问的范围：去掉前缀后，剩下的部分照样要经过 `..`、符号链接和 `.git` 检查。工作区外的绝对路径依然拒绝。

**为什么逐分量检查符号链接，而不是最后 `canonicalize()` 一下看是否在 root 内？**

| 方案 | 取舍 |
|---|---|
| 逐分量拒绝符号链接（采用） | 对不存在的文件也能工作（新建文件时 `canonicalize` 会失败）；规则简单：“路径上任何一段是链接就拒绝” |
| `canonicalize` 后检查前缀 | 新文件无法 canonicalize；而且允许指向工作区内部的链接，会让 `.git` 检查被绕过（`link -> .git`） |
| OS 级沙箱（Landlock、seccomp、App Sandbox） | 真正的隔离，但跨平台成本极高，而且 `run_command` 本来就需要完整权限，收益有限。列为后续路线图 |

**`.git` 的变体**（`is_git_dir_name`）：macOS 和 Windows 的文件系统大小写不敏感，Windows 还会去掉末尾的 `.` 和空格、支持 `name:stream` 备用数据流和 8.3 短名。所以 `.GIT`、`.git.`、`.git::$DATA`、`GIT~1` 都要识别为 `.git`。这是 P0 加固时修掉的一个真实绕过。为什么要保护 `.git`？改写 `.git/hooks/pre-commit` 或 `.git/config` 的 `core.fsmonitor` 可以让下一次普通 `git` 命令执行任意代码，这是从“写文件权限”提升到“执行权限”的经典路径。

**已知限制（写在代码注释里）**：这是“可信、不被并发修改的工作区”下的路径校验。检查和使用之间有时间窗口（TOCTOU），如果有别的进程在中间把目录换成链接，校验可以被绕过。防御这类攻击需要 `openat` + `O_NOFOLLOW` 逐级打开，复杂度高，当前威胁模型（防模型失误和提示注入）不需要。

## 5. 文件读写

### 5.1 读：`read_text` + `read_file`

- 必须是普通文件（`symlink_metadata` 再确认一次），≤ 2 MiB（`MAX_FILE`），UTF-8。
- 用 `file.take(MAX_FILE + 1)` 读取：即使文件在 `metadata` 检查之后被追加变大，也最多读 2 MiB + 1 字节，不会把内存吃满。
- `read_file` 返回带行号的文本（`12: fn main()`），默认 200 行、最多 400 行，输出上限 32 000 字节。行号让模型能精确引用位置，也方便它决定下一次从哪一行继续读。返回 `total_lines` 和 `truncated` 让模型知道还有没有更多。

### 5.2 写：`write_text`

```text
检查大小 ≤ 2 MiB
旧文件存在？ → 必须是普通文件；Unix 上 nlink == 1（拒绝硬链接）
create_dir_all(parent)
在同一目录创建临时文件（Unix 权限 0o666，受 umask 过滤）
写入内容；若有旧文件，复制旧文件权限
sync_all() 刷盘
persist(path) —— 原子 rename 覆盖
```

设计要点：

- **同目录临时文件 + rename** 是 POSIX 下原子替换文件的标准做法：rename 在同一文件系统内是原子的，读者要么看到旧文件，要么看到新文件。临时文件必须和目标在同一目录，跨文件系统的 rename 会失败或退化为复制。
- **拒绝硬链接**：rename 会断开硬链接，另一个名字仍指向旧内容，用户会困惑；更重要的是硬链接可能指向工作区外的文件（例如 `ln ~/.ssh/config ./config`），写入意味着修改外部文件。
- **权限**：`tempfile` 默认创建 `0o600` 的私有文件。P0 加固前，新文件都变成了只有自己可读，脚本失去可执行位。现在新文件用 `0o666 & ~umask`（与普通 `touch` 一致），覆盖已有文件时保留其原有权限。测试：`new_files_follow_umask_and_existing_modes_are_kept`。

### 5.3 编辑：`edit_file`

`old_text` 必须**恰好出现一次**：0 次说明模型记错了内容，多次说明上下文不够，两种情况都失败并提示“请增加上下文后重试”。替换用 `replacen(old, new, 1)`。

| 方案 | 取舍 |
|---|---|
| 唯一字符串替换（采用） | 简单、可预测；模型很擅长复制一段原文；失败时模型能自行修正 |
| 行号区间替换 | 文件在两次调用之间变化后行号失效，容易改错行 |
| unified diff / patch | 模型生成的 diff 经常上下文行数不对、空白不一致，应用失败率高 |
| 替换所有出现 | 一次误改多处，难以察觉 |

### 5.4 `FileChange`：审批预览与撤销

位置：`crates/mako-sdk/src/tools/changes.rs`

交互模式下，执行写入前 `prepare_change` 会计算出 `before`（旧内容或 None）和 `after`（新内容），用于：

1. 审批界面展示 diff（`previous_content` 只在进程内传递，标注了 `#[serde(skip)]`，不会序列化进事件协议）。
2. 执行前 `validate_before_write`：确认文件仍是 `before` 的内容，防止审批等待期间被别人改了。
3. 执行后记入撤销栈，`/undo` 时确认文件仍是 `after` 才恢复，否则停止以保护外部修改。

详见交互审批方案。

## 6. 命令执行：`run_command`

### 6.1 启动

- Unix：`/bin/sh -c SCRIPT`，`process_group(0)` 让命令成为新进程组的组长。
- Windows：`cmd /C SCRIPT`，用 `process_wrap` 把进程放进 **Job Object** 并设置 `KillOnDrop`。
- `current_dir(root)`、`stdin(null)`（防止命令等待输入卡死）、stdout/stderr 管道、`kill_on_drop(true)`。
- 超时 `timeout_secs` 1..=600（`MAX_COMMAND_TIMEOUT_SECS`），默认 30。上限原来是 120 秒，但编译 C++ 项目、`apt-get install` 一大批包、训练小模型，动辄要好几分钟；超过 600 秒的任务应该放到后台跑（见 6.3）。

### 6.2 为什么需要进程组 / Job Object

`kill(pid)` 只杀 shell 本身。`sh -c "sleep 100 & cargo test"` 里的 `sleep` 和 `cargo` 拉起的测试进程都会变成孤儿继续运行，而且它们继承了 stdout 管道，读输出的任务就永远等不到 EOF。

- Unix：`libc::kill(-pgid, SIGKILL)`，负数 PID 表示整个进程组。`ProcessGroup` 结构体实现了 `Drop`，任何路径离开函数（包括 future 被取消、panic）都会杀掉整组。这就是 Rust 的 RAII 用于资源清理。唯一的例外是 6.3 里“正常结束且管道已释放”的情况：这时调用 `ProcessGroup::release()`（内部用 `std::mem::forget`）放弃所有权，drop 时就不再杀进程组。
- Windows：Job Object 关闭时系统会终止 Job 内所有进程，`KillOnDrop` 保证句柄释放时关闭。P0 加固前 Windows 只杀了 `cmd.exe`。

### 6.3 “命令结束了但管道没关”的问题

```mermaid
flowchart TD
  START["spawn，后台任务同时读 stdout/stderr"] --> WAIT{"等待 shell 退出<br/>≤ timeout_secs"}
  WAIT -->|超时| KILL1["立即杀进程组"] --> READ1["再等 2s 读剩余输出"] --> TIMEOUT["返回 timed_out: true"]
  WAIT -->|shell 已退出| GRACE{"2s 内输出读完？"}
  GRACE -->|是| OK["release() 进程组：重定向了输出的后台任务继续运行<br/>返回 exit_code"]
  GRACE -->|否：后台进程仍占着管道| KILL2["杀进程组"] --> READ2["再等 2s"] --> NOTE["返回 exit_code + note：后台进程已被终止"]
```

P0 前的 bug：`npm start &` 这种命令，shell 早已退出，但后台进程持有管道，代码一直等到超时，报告“命令超时”，误导模型以为命令失败。现在 shell 退出后只给 2 秒宽限期（`PIPE_GRACE`），之后杀掉残留进程并如实报告退出码。测试：`finished_command_with_background_child_is_not_reported_as_timeout`。

**2026-12 的第二个 bug（Terminal-Bench 评测发现）：** 输出 2 秒内就读完了的分支，以前也会在函数返回时由 `ProcessGroup` 的 `Drop` 杀掉整组。结果 `nohup make > build.log 2>&1 &` 这种标准写法启动的后台任务，在命令返回的那一刻就被 SIGKILL 了，连 `(setsid daemon &)` 都来不及脱离进程组。加上 120 秒的超时上限，模型根本没办法完成任何超过 2 分钟的任务。现在这个分支会 `release()` 进程组。判断依据是“后台进程是否还占着管道”：占着管道的（`sleep 30 &`）大概率是忘了重定向，仍然杀掉并在 `note` 里提示怎么改；已经重定向走的，说明是有意放到后台的，就保留。超时和取消依然整组杀掉。

### 6.4 输出上限

`capture()` 边读边丢：每个流最多保留 32 000 字节，超过的部分继续读（否则子进程写满管道缓冲会阻塞）但丢弃，最后追加 `[输出已截断]`。用 `from_utf8_lossy` 容忍非 UTF-8 输出。

## 7. 列表与搜索的共同约束

`walk()` 基于 `ignore` crate（ripgrep 的遍历库）：

- 遵守 `.gitignore`（`require_git(false)`：即使不是 git 仓库也读 `.gitignore`）。
- 不跟随符号链接、跳过隐藏文件。
- 额外硬跳过 `.git`、`target`、`node_modules`：即使没写进 `.gitignore`，这些目录也几乎从不是模型想看的东西，却能轻易包含几十万个文件。
- 扫描 10 000 项、结果 500/100 条、总读取 32 MiB 等上限，并返回 `truncated` 和 `skipped`。单个不可读条目只计入 `skipped`，不会让整个列表失败（P0 修复的“搜索中止”问题）。
- `grep`/`glob` 放到 `spawn_blocking` 里跑，大目录遍历不会占住异步线程，取消依然及时。

旧的 `search` 工具（字面量搜索）已被 `grep` 取代，但仍可执行，以兼容旧会话和旧子代理定义。

## 8. 边界与已知限制

- **不是沙箱**：`run_command` 可以做任何当前用户能做的事。系统提示词明确写了“Shell access is full user-level execution”。真正的隔离（容器、Landlock、App Sandbox）在路线图中。
- 路径校验存在 TOCTOU 窗口，假设工作区不被并发恶意修改。
- 只支持 UTF-8 文本文件 ≤ 2 MiB；二进制文件只能通过 `view_image`（图片）或 shell 处理。
- `edit_file` 一次只改一处；多处修改需要多次调用。
- 命令没有交互输入能力（stdin 为 null），不支持需要 TTY 的程序。
- 被保留的后台任务不归 Mako 管理：Mako 退出后它们会继续运行，也没有 `/jobs` 一类的列表。Windows 仍然由 Job Object 在命令结束时统一终止（行为没变）。

## 9. 测试

`crates/mako-sdk/tests/tools.rs` 中的测试名本身就是需求清单，推荐逐个阅读：

| 测试 | 验证 |
|---|---|
| `creates_edits_and_reads_unicode_without_losing_newline` | 中文路径与内容、末尾换行保留 |
| `ambiguous_edits_do_not_modify_file` | 多次匹配时文件不变 |
| `denies_mutation_even_if_model_invents_unauthorized_tool_call` | 模型直接调用未授权工具仍被拒绝 |
| `rejects_path_escape_and_git_writes` | `..`、工作区外绝对路径、`.git` 变体 |
| `rejects_symlink_and_hardlink_writes` | 链接防护 |
| `timeout_terminates_descendants_before_delayed_side_effect` | 超时后子孙进程的延迟副作用不会发生 |
| `cancelling_command_future_terminates_process_group` | 取消 future 时整组被杀（RAII） |
| `windows_cancel_and_timeout_kill_delayed_descendants` | Windows Job Object |
| `finished_command_with_background_child_is_not_reported_as_timeout` | 后台进程不误报超时 |
| `background_job_with_redirected_output_keeps_running` | `nohup ... > log 2>&1 &` 在命令返回后继续运行 |
| `detached_daemon_started_right_before_exit_keeps_running` | 命令结束前一刻 `setsid` 启动的守护进程不被误杀 |
| `long_timeouts_up_to_ten_minutes_are_accepted` | `timeout_secs` 最大 600；超过时错误信息提示放到后台 |
| `absolute_paths_inside_workspace_are_accepted` | 工作区内绝对路径可读、可写、可列目录 |
| `absolute_paths_outside_workspace_are_still_rejected` | 工作区外绝对路径和 `.git` 仍被拒绝 |
| `search_and_list_skip_unreadable_entries` | 不可读条目不中断 |

## 10. 延伸阅读

- [Agent 主循环](../../agent-loop/04-engineering/technical-design.md)：工具在循环中如何被调度
- [交互审批与撤销](../../interactive-approvals/04-engineering/technical-design.md)
- [grep / glob](../../grep-glob/04-engineering/technical-design.md)
