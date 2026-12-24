# Hooks

Hooks 是在 Agent 工作的固定时机自动运行的 shell 命令：工具调用前后、提交消息时、准备结束时等。命令的退出码和输出可以拦截操作、改写参数、给模型反馈或补充上下文。格式与 Claude Code 的 hooks 相同。设计取舍见[技术方案](hooks/04-engineering/technical-design.md)。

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

## 查看与排错

- `/hooks`：按事件列出所有 hooks、matcher、超时、来源和是否已信任，以及配置问题。
- hook 失败、`systemMessage`、Stop 要求继续等都会在对话中显示为 `Hook · 事件：…`；`run` 模式打印到 stderr：`[hook 事件] …`。
