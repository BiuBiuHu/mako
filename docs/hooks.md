# Hooks

Hooks 是在 Agent 工作的固定时机自动运行的 shell 命令：工具调用前后、提交消息时、准备结束时等。命令的退出码和输出可以拦截操作、改写参数、给模型反馈或补充上下文。格式与 Claude Code 的 hooks 相同。设计取舍见[技术方案](hooks/04-engineering/technical-design.md)。

## 工作原理

写在 `AGENTS.md` 里的要求靠模型自觉，它可能会忘。Hooks 由 Mako 在固定时机执行，**不管模型怎么想都会发生**：

```mermaid
flowchart TD
  S[SessionStart<br/>会话开始] --> U[UserPromptSubmit<br/>你发送消息]
  U --> M[模型思考]
  M -- 要用工具 --> P[PreToolUse<br/>可以拦截、改参数]
  P --> A[审批] --> R[执行工具] --> Q[PostToolUse<br/>可以格式化、给反馈]
  Q --> M
  M -- 准备结束 --> T[Stop<br/>可以要求继续]
  T -- 阻止 --> M
  T -- 放行 --> E[结束]
```

每个 hook 就是一条普通命令。Mako 通过标准输入告诉它发生了什么，它通过退出码回答：

```text
Mako ──stdin: {"tool_name":"run_command","tool_input":{"command":"rm -rf build"}}──→ 你的命令
Mako ←──退出码 2，stderr: "禁止 rm -rf"────────────────────────────────────── 你的命令
  └─→ 不执行，并把“禁止 rm -rf”告诉模型，模型换一种做法
```

最后一步很关键：**原因会交给模型**。所以错误信息要写明该怎么办，而不只是“不允许”。

| 想做的事 | 用哪个事件 |
|---|---|
| 禁止某些命令或文件 | `PreToolUse` |
| 改完自动格式化、检查 | `PostToolUse` |
| 测试不通过就不让结束 | `Stop` |
| 每次开始时补充信息，如当前分支 | `SessionStart` |
| 检查你自己发出的内容，如误贴的密钥 | `UserPromptSubmit` |

Hooks 以你的身份直接运行，**不经过审批**。请像对待自己写的脚本一样检查它们。

## 配置

### 用户配置（总是生效）

写在 `~/.mako/config.toml`（`mako init --user` 生成）或 `--config` 指定的 TOML 里：

```toml
# 禁止 rm -rf：退出码 2 = 阻止，stderr 是给模型的原因
[[hooks.PreToolUse]]
matcher = "Bash"                       # 也可以写 Mako 工具名 run_command
hooks = [{ type = "command", command = "~/.mako/hooks/no-rm.sh", timeout = 10 }]

# 改完文件自动格式化
[[hooks.PostToolUse]]
matcher = "Edit|Write"                 # = edit_file|write_file
hooks = [{ type = "command", command = "cargo fmt --all 2>&1 >/dev/null || true" }]

# 结束前检查测试
[[hooks.Stop]]
hooks = [{ type = "command", command = "./scripts/check-tests.sh" }]
```

用户配置写错会直接启动失败并指出哪一条，避免“以为有保护其实没加载”。

### 项目配置（需要信任）

`.mako/settings.json`（提交到仓库）或 `.mako/settings.local.json`（个人，不提交）：

```json
{
  "hooks": {
    "PostToolUse": [
      { "matcher": "Edit|Write", "hooks": [{ "type": "command", "command": "npx prettier --write \"$(jq -r .tool_input.path)\"" }] }
    ]
  }
}
```

项目 hooks 会在你的电脑上执行命令，所以默认不运行：

- TUI 启动时会提示“发现项目 hooks”，输入 `/hooks` 查看具体命令，确认可信后输入 `/hooks trust`。只对本次会话有效，`/new` 或配置文件改动（`/reload`）后需要重新信任。
- 非交互模式（`run` / `chat` / `serve`）加 `--trust-project-hooks`。

## 事件

| 事件 | 时机 | matcher 匹配 | 能否阻止 |
|---|---|---|---|
| `SessionStart` | 会话第一条消息前 | `startup` / `resume` / `clear` | 否；stdout 作为模型上下文 |
| `UserPromptSubmit` | 消息发送给模型前 | 不使用 | 能：消息不发送；stdout 作为模型上下文 |
| `PreToolUse` | 工具调用前（审批之前） | 工具名 | 能：不执行，原因给模型 |
| `PostToolUse` | 工具执行后（成功或失败） | 工具名 | 只能反馈：原因作为 `hook_feedback` 给模型 |
| `Stop` | 主代理准备结束 | 不使用 | 能：让它继续工作（每次任务最多 5 次） |
| `SubagentStop` | 子代理/队友准备返回 | 不使用 | 能：同上 |
| `PreCompact` | 压缩上下文前 | `manual` / `auto` | 否，只通知 |

工具事件覆盖所有真正执行的调用：模型直接调用、Code Mode 脚本里的调用、子代理和队友的调用都会触发。`update_todos`、`present_plan` 等内部控制工具不触发。

**matcher**：不写、空字符串或 `*` 匹配全部；只含字母、数字、`_`、`-`、`,`、`|`、空格时是精确名列表（`Edit|Write`）；含其它字符时是正则（`^mcp__github__.*`）。可以写 Claude Code 的工具名：`Bash`=`run_command`、`Read`=`read_file`、`Write`=`write_file`、`Edit`=`edit_file`、`Glob`、`Grep`、`LS`=`list_files`、`WebFetch`、`WebSearch`。

## 命令收到什么

命令在工作区根目录运行，环境变量 `MAKO_PROJECT_DIR`（以及 `CLAUDE_PROJECT_DIR`）是工作区路径，stdin 是一行 JSON：

```json
{"session_id":"…","transcript_path":"…/x.session.json","cwd":"/work/app","permission_mode":"default",
 "hook_event_name":"PreToolUse","tool_name":"run_command","tool_input":{"command":"rm -rf build"},"tool_use_id":"call_1"}
```

- `PostToolUse` 多一个 `tool_response`（Mako 的工具结果，含 `ok`）。
- `UserPromptSubmit` 是 `prompt`；`Stop` / `SubagentStop` 是 `stop_hook_active`、`last_assistant_message`；`SessionStart` 是 `source`；`PreCompact` 是 `trigger`、`custom_instructions`。
- 注意 `tool_input` 是 Mako 的参数名：`edit_file` 是 `path` / `old_text` / `new_text`，`write_file` 是 `path` / `content`，与 Claude Code 的 `file_path` / `old_string` 不同。

## 命令怎么回应

**退出码**：`0` 成功；`2` 阻止（stderr 是原因）；其它不阻止，只在界面提示“hook 失败，已忽略”。超时（默认 60 秒，可设 1..=600）也按失败处理并结束命令。

**JSON 输出**（退出码 0 且 stdout 是一个 JSON 对象时）：

```json
{
  "continue": true,                    // false = 结束本次任务，stopReason 是原因
  "systemMessage": "只显示给用户的提示",
  "decision": "block", "reason": "…",  // 阻止（PostToolUse 中是反馈）
  "hookSpecificOutput": {
    "permissionDecision": "allow",     // PreToolUse：allow 跳过审批 / ask 强制审批 / deny 阻止
    "permissionDecisionReason": "…",
    "updatedInput": {"command": "ls"}, // PreToolUse：整体替换工具参数
    "additionalContext": "给模型的补充信息"
  }
}
```

`allow` 只跳过审批弹窗，不能推翻你在本轮已经拒绝过的同一操作，也不能授予启动时没开的能力（非交互模式没加 `--allow-shell` 时仍不能执行命令）。

## 例子：禁止 rm -rf

```sh
#!/bin/sh
# ~/.mako/hooks/no-rm.sh
if jq -r '.tool_input.command' | grep -Eq 'rm +-[a-z]*r[a-z]*f|rm +-[a-z]*f[a-z]*r'; then
  echo "禁止 rm -rf，请改用 git clean 或说明原因" >&2
  exit 2
fi
```

把脚本设为可执行：`chmod +x ~/.mako/hooks/no-rm.sh`。脚本用到 [`jq`](https://jqlang.org)，需要先安装。

这只能防住常见的写法，防不住刻意绕过，比如换成 `find -delete`。它的作用是减少失误，不是安全边界。

## 例子：保护指定的文件

```sh
#!/bin/sh
# ~/.mako/hooks/protect.sh，matcher 写 "Edit|Write"
path=$(jq -r '.tool_input.path // empty')
case "$path" in
  *.lock|*.env|*migrations/*)
    echo "$path 不能直接修改。锁文件请用包管理器更新，迁移请新建文件" >&2
    exit 2 ;;
esac
```

模型仍然可以用命令改这些文件，想一并拦住，要再给 `Bash` 加一条检查。

## 例子：测试不通过就不许结束

```sh
#!/bin/sh
# scripts/check-tests.sh，用于 Stop
[ -z "$(git status --porcelain -- src tests)" ] && exit 0   # 没有改动代码，不用检查
if ! out=$(pytest -q 2>&1); then
  { echo "测试没有通过，请修复后再结束："; echo "$out" | tail -n 30; } >&2
  exit 2
fi
```

模型准备结束时，测试失败的输出会交给它，让它接着修。每次任务最多阻止 5 次，不会无限循环。测试较慢时，把 `timeout` 调大，默认 60 秒，最大 600 秒。

## 例子：告诉模型当前分支

```toml
[[hooks.SessionStart]]
hooks = [{ type = "command", command = "echo \"当前分支：$(git branch --show-current)\"" }]
```

`SessionStart` 的标准输出会作为补充信息交给模型。

## 编写和调试

先不经过 Mako，直接给脚本喂一段 JSON，看退出码：

```sh
echo '{"tool_input":{"command":"rm -rf build"}}' | ~/.mako/hooks/no-rm.sh; echo "退出码 $?"
```

常见的错误：

| 现象 | 原因 |
|---|---|
| 从来不触发 | matcher 不匹配，或者项目 hooks 没有 `/hooks trust` |
| 触发了却没有拦住 | 用了退出码 1。只有 **2** 才是阻止，其他非零值按“hook 自己出错”处理 |
| 参数总是空的 | 用了 Claude Code 的字段名，如 `file_path`。Mako 的是 `path` |
| 每次改文件都卡很久 | 在 `PostToolUse` 里做了整个项目的检查，请只处理刚改的文件，或移到 `Stop` |

出错时不阻止，是为了不让一个写坏的脚本把所有工作卡死。因此重要的拦截脚本要自己处理好异常。

## 查看与排错

- `/hooks`：按事件列出所有 hooks、matcher、超时、来源和是否已信任，以及配置问题。
- hook 失败、`systemMessage`、Stop 要求继续等都会在对话中显示为 `Hook · 事件：…`；`run` 模式打印到 stderr：`[hook 事件] …`。
