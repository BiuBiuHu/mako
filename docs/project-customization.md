# 项目级定制

从工作区根启动 `./mako tui --workspace /path/to/project`，用 `/project` 查看当前加载来源与诊断。工作区为信任和发现边界，不读取主机全局设置，不通过 symlink 导入其他目录。

```text
project/
├── AGENTS.md
├── src/agent.md
└── .mako/
    ├── rules/rust.md
    ├── skills/check/SKILL.md
    └── agents/reviewer.md
```

## 指令文件

同一目录按 `AGENTS.override.md` → `AGENTS.md` → `agent.md` → `AGENT.md` → `CLAUDE.md` 选一份；根目录到子目录的文件都标记来源和适用目录。深层指令仅适用于该目录。文件内容作为模型项目上下文，不是修改权限的程序策略。

不想手写时，在 TUI 中执行 `/init [重点]`：模型会调研项目后生成 `AGENTS.md`，或就地改进当前生效的指令文件（例如只有 `CLAUDE.md` 时改的就是它，不会新建 `AGENTS.md` 把它遮住）。写入前会请求审批，完成后自动重新加载。

```md
# 项目约定
使用 cargo fmt、cargo test 验证改动。
改动公共接口时同步更新文档。
```

## Skills

```markdown
---
name: check
description: 修改 Rust 代码后检查编译与测试
---
先查看 Cargo.toml，确定受影响的 crate。
运行相应测试并说明结果；命令执行仍需要宿主授权。
支持材料相对本 SKILL.md 所在目录查找。
```

保存到 `.mako/skills/check/SKILL.md`。`/skills` 查看目录，`/skill check 检查本次改动` 显式激活（以 `$` 开头的普通消息不再被当作技能调用）；模型也能用 activate_skill 按需加载。启动上下文只放名称/描述/路径，不预先塞入所有技能正文。支持 name/description 和描述性 license/compatibility/metadata；allowed-tools、context、disable-model-invocation 等未实现的控制字段会诊断并跳过定义，避免静默忽略约束。scripts/references/assets 可放技能目录下，通过普通文件工具访问；脚本不会因加载技能自动执行。

## Rules

`.mako/rules/rust.md`：

```markdown
---
paths:
  - "src/**/*.rs"
  - "crates/**/*.rs"
---
错误要携带上下文，禁止在生产路径使用 unwrap。
```

省略 paths 表示全工作区约定。paths 支持 glob 字符串数组或逗号分隔字符串，解析后带作用域送给模型；它不是 OS 文件访问控制。无效 YAML/glob 会跳过并产生诊断，不能意外变成全局规则。

## Subagents

`.mako/agents/reviewer.md`：

```markdown
---
name: reviewer
description: 审查 Rust 变更的正确性和测试缺口
tools: [Read, Grep, Glob]
model: inherit
---
阅读相关代码与测试，返回按影响排序的问题和文件位置。
只提供审查意见，不修改文件。
```

`/agents` 查看定义；`/agent reviewer 审查本次变更` 直接执行，模型也可用 run_subagent 委派。

每个子代理有独立对话，不复制父会话历史；使用当前模型，model 只支持 inherit 或当前模型 ID。tools 默认 read_file/list_files/glob/grep，可选 write_file/edit_file/run_command。支持 Read/Glob/Grep/Write/Edit/Bash 别名（Glob→glob，Grep→grep；旧配置中的 search 视为 grep）。disallowedTools 支持完整工具名列表并优先排除，不支持 `Bash(command *)` 等命令模式；不支持或空的配置会明确拒绝，不静默扩大权限。

定义子代理可以请求哪些工具，不会授予工具权限。写入与 Shell 同样经过父 Runtime 审批，弹窗显示子代理名；取消父任务会取消子任务。每任务最多 4 次委派，每次最多 8 轮模型调用，禁止子代理递归委派；无持久后台进程或 hooks。未支持的 agent frontmatter 字段产生诊断并跳过该定义，不能假定其他产品配置全部兼容。

## 兼容目录与重载

skills/rules/agents 从顶层目录、`.claude/`、`.agents/`、旧版 `.han-agent/`、`.mako/` 依次发现，同名 skill/agent 后者覆盖，覆盖会产生诊断；规则合并并保留来源。支持嵌套配置文件夹，扫描深度和条目数量有上限。

单文件上限 64 KiB，指令/规则与目录上下文总预算 256 KiB；数量或格式问题在启动及 `/project` 显示。配置变更后使用 `/reload`；文件指纹与元数据绑定，正文修改不会偷偷沿用旧 paths/tools。加载配置不会自动执行命令、脚本、hooks 或插件。工作区的 `.mcp.json` / `.mako/mcp.json` 需要用户输入 `/mcp trust` 后才会启动，见 [MCP 服务器](mcp.md)。

`/permissions` 查看权限，`/permissions reset` 空闲时撤销会话授权。写入权限和 Shell 分开；Shell 是当前用户命令能力，没有 OS 沙箱。项目规则不构成提权通道。

## 本地偏好与会话

`.mako/ui.json` 仅记住 provider/model 和相对会话路径，TUI 默认在 `.mako/sessions/` 创建会话；每次启动都是新会话，用 `/resume` 恢复之前的。显式 CLI 参数优先；偏好里的路径同样经过工作区路径校验。`/new` 保留旧文件并新建会话。偏好与会话均不包含宿主 API Key 或持久权限，建议把 `.mako/ui.json`、`*.session.json` 加入项目 `.gitignore`。

参考方案：[Codex 项目指令](https://developers.openai.com/codex/guides/agents-md)、[Codex skills](https://developers.openai.com/codex/skills)、[Claude Code 项目记忆与规则](https://code.claude.com/docs/en/memory)、[Claude Code subagents](https://code.claude.com/docs/en/sub-agents)。本实现支持上文列出的约定和限制。

Mako 优先读取 `.mako/ui.json`；不存在时读取 `.han-agent/ui.json` 并恢复其中旧会话路径。保存后写入 `.mako/ui.json`，旧文件保留。系统凭证继续使用旧服务标识，无需重新输入已经保存的 Key。
