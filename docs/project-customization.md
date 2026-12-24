# 项目定制

模型每次开新会话都不记得你的项目。把约定、流程和专用助手写成文件放进仓库，Mako 会在启动时读取，团队里的每个人都能用到同一套。

不确定该用哪一种？先看[扩展机制怎么选](concepts/extending.md)。

| 机制 | 文件 | 内容 | 占用上下文 |
|---|---|---|---|
| [指令](#指令) | `AGENTS.md` | 任何任务都要遵守的约定 | 全文，每次请求 |
| [规则](#规则) | `.mako/rules/*.md` | 只针对某些文件的约定 | 全文，每次请求 |
| [技能](#技能) | `.mako/skills/<名字>/SKILL.md` | 不常用的多步流程 | 平时只有名称和描述 |
| [子代理](#subagents) | `.mako/agents/<名字>.md` | 有独立对话的专用助手 | 平时只有名称和描述 |

```text
project/
├── AGENTS.md                      # 全项目的指令
├── src/AGENTS.md                  # 只适用于 src/
└── .mako/
    ├── rules/rust.md
    ├── skills/release/SKILL.md
    └── agents/reviewer.md
```

## 工作原理

```mermaid
flowchart LR
  A[启动或 /reload] --> B[扫描工作区里的约定位置]
  B --> C[指令和规则的正文]
  B --> D[技能和子代理的名称、描述]
  C --> E[系统提示词<br/>每次请求都发送]
  D --> E
  E --> F{模型判断需要}
  F -- activate_skill --> G[技能正文加入当前对话]
  F -- run_subagent --> H[另开一段对话执行，只带回结论]
```

由此可以推出几件事：

- **它们都是给模型看的文字，不是程序限制。** 写“禁止修改 X”能让模型倾向于不改，但不能保证。必须保证的事请用 [hooks](hooks.md)。
- **它们不能增加权限。** 仓库里写“允许执行所有命令”没有任何作用，权限只来自你的审批和启动参数。
- **指令和规则越长，每次请求越贵**，重点也越容易被淹没。
- **启动时读一次。** 修改之后要用 `/reload`，或重新启动。

工作区就是边界：只读取工作区里的文件，不跟随符号链接，也没有对所有项目生效的全局指令文件。

## 指令

最简单的做法是在界面里输入 `/init`。Mako 会调查项目，生成 `AGENTS.md`，写入前请你审批。已经有指令文件时会就地改进。可以附带重点，如 `/init 重点写清楚怎么跑集成测试`。

自己写的话，一份好的指令大致是这样：

```md
# 项目约定

## 命令
- 构建：`cargo build`
- 测试：`cargo test -p <包名>`，全量测试约 6 分钟，只在提交前运行
- 格式化：`cargo fmt --all`

## 结构
- `crates/core` 不能依赖 `crates/cli`
- `src/gen/` 是自动生成的，修改 `schema/` 后运行 `make gen`

## 约定
- 错误信息用中文，附带出错的文件名
- 修改公共接口时，同步更新 `docs/api.md`
```

| 该写 | 不必写 |
|---|---|
| 命令、耗时、常见的坑 | “写高质量的代码”这类空话 |
| 代码里看不出来的约束 | 看目录就知道的结构 |
| 它反复做错的事 | 完整的编码规范，让格式化工具去管 |

### 多个文件时用哪个

**同一个目录里只读一份**，按这个顺序取第一个存在的：

```text
AGENTS.override.md → AGENTS.md → agent.md → AGENT.md → CLAUDE.md
```

所以已有 `CLAUDE.md` 的项目可以直接使用。但如果又新建了 `AGENTS.md`，原来的 `CLAUDE.md` 就不再生效。

**不同目录的文件都会读取**，并注明适用范围。子目录的指令只针对该目录，更具体的优先。

`AGENTS.override.md` 适合临时覆盖或个人使用，可以加进 `.gitignore`。

## 规则

`.mako/rules/api.md`：

```markdown
---
paths:
  - "src/api/**/*.rs"
---
- 所有错误都用 `ApiError` 返回，不要直接返回字符串
- 新增接口时，在 `tests/api/` 下加一个对应的测试
```

`paths` 是文件匹配模式，省略时适用于全部文件。它告诉模型这些约定**针对哪些文件**，既不限制模型访问其他文件，也不会减少上下文占用，因为正文始终会发送。

格式有错时，Mako 会跳过整份文件并给出诊断，不会把它当成全局规则。

## 技能

适合步骤多、偶尔才用、顺序不能错的流程。`.mako/skills/release/SKILL.md`：

```markdown
---
name: release
description: 发布新版本时使用：更新版本号、生成更新日志、打标签
---
1. 确认当前在 main 分支且没有未提交的改动，否则停下来告诉用户。
2. 运行 `git log $(git describe --tags --abbrev=0)..HEAD --oneline`，整理成更新日志。
3. 更新 `Cargo.toml` 的版本号和 `CHANGELOG.md`。
4. 运行 `cargo test`。失败就停止。
5. 提交并打标签。**不要推送**，告诉用户推送命令。

更新日志的格式参考本目录下的 `template.md`。
```

两种触发方式：

- 你指定：`/skill release 发布 1.4.0`
- 模型自己判断需要，按名称加载。所以 `description` 要写清楚**什么时候用**，它是模型判断的唯一依据。

模板、脚本等可以放在同一个目录里，模型用普通的文件工具读取。脚本不会因为加载技能而自动运行，执行时照常审批。

用 `/skills` 查看已加载的技能。以 `$` 开头的消息不会触发技能，请用 `/skill`。

## Subagents

子代理有自己独立的对话，做完只把结论交回来。适合需要读很多文件、但你只关心结论的工作。`.mako/agents/reviewer.md`：

```markdown
---
name: reviewer
description: 审查代码改动的正确性和测试缺口
tools: [Read, Grep, Glob]
model: inherit
---
你负责审查代码。先读改动涉及的文件，再读调用它们的地方和已有测试。
只报告会导致错误的问题，每条写明文件、行号、触发条件。
按严重程度排序，没有问题就直接说没有。不要提代码风格。
```

- 你指定：`/agent reviewer 审查 src/auth 下最近的改动`
- 模型自己委派。

### 要点

- **它看不到主对话。** 任务要写完整，不能说“刚才那个文件”。
- **`tools` 只能收窄权限。** 默认只读。写上 `Write`、`Edit`、`Bash` 之后，每次操作仍要你审批，窗口会标明是哪个子代理。
- 联网和 MCP 工具默认没有，要写明，如 `tools: [Read, WebFetch, mcp__github__search_issues]`。
- 每个任务最多委派 4 次，每次最多 8 轮。子代理不能再委派别人。
- 它用的是当前模型，`model` 只能写 `inherit` 或当前的模型 ID。
- 取消主任务时会一起停止。

工具名可以用 Mako 的，也可以用 Claude Code 的：

| 别名 | Mako 工具 | 别名 | Mako 工具 |
|---|---|---|---|
| `Read` | `read_file` | `Write` | `write_file` |
| `Glob` | `glob` | `Edit` | `edit_file` |
| `Grep` | `grep` | `Bash` | `run_command` |
| `WebFetch` | `web_fetch` | `WebSearch` | `web_search` |

`disallowedTools` 可以排除工具，优先于 `tools`。不支持 `Bash(git *)` 这种按命令过滤的写法，遇到时会拒绝加载，而不是忽略限制。

## 与其他工具共用

技能、规则和子代理会从这些目录依次读取，已有 Claude Code 等配置的项目通常可以直接用：

```text
项目根目录 → .claude/ → .agents/ → .han-agent/（旧版） → .mako/
```

同名的技能或子代理，后面的覆盖前面的；规则不覆盖，全部保留。

遇到 Mako 没有实现的控制字段，如技能里的 `allowed-tools`，会跳过这份定义并给出诊断。悄悄忽略一条限制，比不加载更危险。

## 数量和大小限制

| 项目 | 上限 |
|---|---|
| 单个文件 | 64 KiB |
| 指令、规则和目录说明合计 | 256 KiB |
| 描述 | 500 个字符 |

这只是硬上限。实际使用时，指令和规则加起来最好控制在几 KB 以内。

## 检查和排错

| 命令 | 作用 |
|---|---|
| `/project` | 列出加载了哪些文件，以及所有诊断信息 |
| `/skills`、`/rules`、`/agents` | 分别查看各类定义 |
| `/reload` | 修改后重新读取 |

| 现象 | 原因 |
|---|---|
| 改了没有效果 | 没有 `/reload` |
| `CLAUDE.md` 没有生效 | 同一目录里有优先级更高的 `AGENTS.md` |
| 技能没有出现在 `/skills` | 开头的 YAML 有误，或含有不支持的字段，看 `/project` 的诊断 |
| 模型从不主动用某个技能 | `description` 没有写明什么时候用 |
| 子代理说没有某个工具 | `tools` 里没写，或者启动时没有授权 |
| 提示超过 256 KiB | 精简指令，把长流程改成技能 |

## 其他项目文件

`.mako/` 里还有 hooks、MCP 配置和会话等文件，哪些该提交到 Git 见[文件位置](guide/configuration.md#文件位置)。其中 hooks 和 MCP 会运行程序，需要先信任才生效，见 [Hooks](hooks.md) 和 [MCP](mcp.md)。

旧版的 `.han-agent/ui.json` 在没有 `.mako/ui.json` 时仍会读取，之后保存到新位置，旧文件保留。

设计思路和实现见[技术方案](project-customization/04-engineering/technical-design.md)。
