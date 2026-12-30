# Mako 文档

文档分四层，从会用到会改。每一层都可以单独读，需要时再往下走：

| 层次 | 回答什么 | 适合谁 | 入口 |
|---|---|---|---|
| 1. 使用手册 | 怎么做 | 所有用户 | [guide/](guide/README.md) |
| 2. 原理 | 为什么是这样 | 想用得更好、更放心的用户 | [concepts/](concepts/README.md) |
| 3. 参考手册 | 某项功能的全部细节 | 需要配置或接入的用户 | [见下表](#参考手册) |
| 4. 技术方案 | 代码怎么实现，为什么这样设计 | 开发者 | [见下文](#技术方案) |

## 按目的选择

| 我想 | 建议顺序 |
|---|---|
| 尽快用起来 | [快速上手](guide/getting-started.md) → [配置模型](guide/models.md) → [常见任务怎么做](guide/workflows.md) |
| 弄懂原理 | [Mako 是怎么工作的](concepts/how-mako-works.md) → [上下文与费用](concepts/context.md) → [权限与安全](concepts/permissions-and-safety.md) |
| 给团队配置 | [扩展机制怎么选](concepts/extending.md) → [项目定制](project-customization.md) → [Hooks](hooks.md) |
| 放进脚本或 CI | [脚本与自动化](guide/automation.md) → [权限与安全](concepts/permissions-and-safety.md) |
| 参与开发 | [多包架构](architecture.md) → [学习路线](#学习路线推荐顺序) |
| 解决报错 | [常见问题](guide/troubleshooting.md) |

## 参考手册

| 文档 | 内容 |
|---|---|
| [installation.md](installation.md) | 安装、升级、回退、卸载 |
| [custom-providers.md](custom-providers.md) | 自定义模型供应商的全部字段 |
| [project-customization.md](project-customization.md) | 指令、规则、技能、子代理 |
| [mcp.md](mcp.md) | 接入外部工具服务器 |
| [hooks.md](hooks.md) | 固定时机自动运行的命令 |
| [web-search.md](web-search.md) | 联网搜索与网页读取 |
| [runtime-protocol.md](runtime-protocol.md) | `mako serve` 的 JSONL 协议 |
| [guide/configuration.md](guide/configuration.md) | 配置项、环境变量、文件位置 |

## 技术方案

每个已实现的功能都有一篇技术方案，放在 `docs/<功能>/04-engineering/technical-design.md`，按同一结构编写：

1. **一句话结论**：这个功能是什么、核心思路是什么
2. **要解决的问题**：为什么需要它、难点在哪
3. **架构与数据流**：组件关系图、时序图
4. **关键代码路径**：具体到文件和函数，可以对照源码阅读
5. **设计决策与取舍**：采用的方案、放弃的方案以及原因
6. **边界与已知限制**
7. **测试**：哪些测试覆盖了它，测试名本身就是需求清单

> 约定：新功能在同一个 PR 中提交技术方案，并更新本页。改变了用户能看到的行为时，同时更新使用手册；改变了工作原理时，同时更新 concepts。

### 学习路线（推荐顺序）

先读一遍[原理](concepts/README.md)建立整体印象，再按下面的顺序对照源码读，每一步都建立在上一步之上：

| 步骤 | 读什么 | 读完能回答 |
|---|---|---|
| 1 | [多包架构](architecture.md) | 四个 crate 各管什么，依赖方向为什么是单向的 |
| 2 | [Agent 主循环](agent-loop/04-engineering/technical-design.md) | 一次任务从输入到完成，中间发生了什么 |
| 3 | [模型接入、流式输出与思考内容](model-provider/04-engineering/technical-design.md) | 怎么和大模型 API 通信，流断了怎么办 |
| 4 | [工作区工具](workspace-tools/04-engineering/technical-design.md) | 模型怎么读写文件、跑命令，怎么防止越界 |
| 5 | [Runtime 控制层、事件与快照](runtime-control/04-engineering/technical-design.md) | 界面和 Agent 怎么并发协作，取消怎么传递 |
| 6 | [交互审批与撤销](interactive-approvals/04-engineering/technical-design.md) | “边干边问”是怎么实现的 |
| 7 | [会话持久化](session-persistence/04-engineering/technical-design.md) | 崩溃后怎么接着干，对话为什么永远合法 |
| 8 | [TUI 架构与交互模型](tui-architecture/04-engineering/technical-design.md) | 终端界面怎么做到流畅且不丢状态 |
| 9 | 按兴趣读下面的功能方案 | |

### 全部技术方案

#### 核心执行

| 功能 | 技术方案 | 主要代码 |
|---|---|---|
| Agent 主循环（工具循环、取消、轮数上限、子代理调度） | [agent-loop](agent-loop/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent.rs` |
| 模型接入、SSE 流式、思考内容、重试、厂商配置 | [model-provider](model-provider/04-engineering/technical-design.md) | `crates/mako-sdk/src/provider.rs`、`provider/streaming.rs`、`config.rs` |
| 自定义模型供应商：用户级配置、逐字段合并、Anthropic Messages 协议、鉴权头与自定义头 | [custom-providers](custom-providers/04-engineering/technical-design.md) | `crates/mako-sdk/src/config.rs`、`provider/http.rs`、`provider/anthropic.rs` |
| 用命令行添加供应商 `mako providers add`：保留注释地修改配置、隐藏输入 Key | [provider-add-command](provider-add-command/04-engineering/technical-design.md) | `apps/mako/src/providers.rs` |
| 千问 Token Plan 接入：订阅制端点、独立 Key 与模型目录、DashScope 思考参数复用 | [qwen-token-plan](qwen-token-plan/04-engineering/technical-design.md) | `crates/mako-sdk/src/config.rs` |
| 接入 magpie 本机模型网关：内置供应商、免密钥、从 `/v1/models` 取模型与上下文窗口 | [magpie](magpie/04-engineering/technical-design.md) | `crates/mako-sdk/src/magpie.rs`、`apps/mako/src/main.rs`、`apps/mako/src/ui.rs` |
| 模型输出上限：长回复的字节上限、`max_tokens`、摘要关思考与截断重试 | [model-output-limits](model-output-limits/04-engineering/technical-design.md) | `crates/mako-sdk/src/provider.rs`、`provider/streaming.rs`、`config.rs`、`crates/mako-runtime/src/agent/compaction.rs` |
| 断流恢复与长思考显示：连接中断自动重试、`/retry` 恢复目标、思考区高度稳定与 64k 上限 | [stream-resilience](stream-resilience/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent.rs`、`crates/mako-sdk/src/provider.rs`、`crates/mako-tui/src/conversation.rs` |
| Runtime 控制层、事件/快照、`serve` JSONL 协议 | [runtime-control](runtime-control/04-engineering/technical-design.md) | `crates/mako-runtime/src/control.rs`、`events.rs`、`apps/mako/src/bridge.rs` |
| 会话持久化、恢复、`/new`、`/resume` | [session-persistence](session-persistence/04-engineering/technical-design.md) | `crates/mako-runtime/src/session.rs`、`history.rs` |

#### 工具与安全

| 功能 | 技术方案 | 主要代码 |
|---|---|---|
| 工作区工具（文件读写、Shell、路径校验、进程清理） | [workspace-tools](workspace-tools/04-engineering/technical-design.md) | `crates/mako-sdk/src/tools.rs` |
| 正则搜索 grep 与按模式找文件 glob | [grep-glob](grep-glob/04-engineering/technical-design.md) | `crates/mako-sdk/src/tools/finder.rs` |
| 交互审批、会话授权、`/undo` | [interactive-approvals](interactive-approvals/04-engineering/technical-design.md) | `crates/mako-runtime/src/approvals.rs`、`crates/mako-sdk/src/tools/changes.rs` |
| Code Mode `/code` | [code-mode](code-mode/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/code_mode.rs` |
| MCP（外部工具服务器） | [mcp](mcp/04-engineering/technical-design.md) | `crates/mako-sdk/src/mcp/` |
| Hooks：工具调用前后、提交消息、结束前等时机自动运行用户命令（兼容 Claude Code 格式） | [hooks](hooks/04-engineering/technical-design.md) | `crates/mako-sdk/src/hooks.rs`、`crates/mako-runtime/src/agent/hooks.rs` |
| 联网搜索 `web_search` 与网页读取 `web_fetch` | [web-search](web-search/04-engineering/technical-design.md) | `crates/mako-sdk/src/web/` |

#### 上下文管理

| 功能 | 技术方案 | 主要代码 |
|---|---|---|
| 上下文自动压缩与 `/compact` | [context-compaction](context-compaction/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/compaction.rs` |
| 上下文占用显示（状态栏与 `/context`） | [context-usage](context-usage/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/usage.rs` |
| 按模型的上下文窗口、提示词中的模型名 | [model-context-window](model-context-window/04-engineering/technical-design.md) | `crates/mako-sdk/src/config.rs`、`crates/mako-runtime/src/agent.rs` |
| 提示词缓存命中率（状态栏与 `/context`） | [cache-hit-rate](cache-hit-rate/04-engineering/technical-design.md) | `crates/mako-sdk/src/provider/cache.rs`、`crates/mako-runtime/src/agent/usage.rs` |
| 图片多模态输入 | [image-input](image-input/04-engineering/technical-design.md) | `crates/mako-sdk/src/image.rs` |

#### 任务组织与项目定制

| 功能 | 技术方案 | 主要代码 |
|---|---|---|
| 目标模式 `/goal` | [goal-mode](goal-mode/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/goal.rs` |
| 团队模式 `/team` | [agent-team](agent-team/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/team.rs` |
| 待办清单与计划模式（`/plan`、`/approve`） | [todos-plan-mode](todos-plan-mode/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/planning.rs` |
| 运行中插话 | [mid-run-steering](mid-run-steering/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/steering.rs` |
| 项目定制（AGENTS.md、rules、skills、subagents） | [project-customization](project-customization/04-engineering/technical-design.md) | `crates/mako-sdk/src/project.rs`、`crates/mako-runtime/src/agent/extensions.rs` |
| `/init` 生成项目指令文件 | [init-command](init-command/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/init.rs` |

#### 界面与宿主

| 功能 | 技术方案 | 主要代码 |
|---|---|---|
| TUI 架构与交互模型（事件循环、输入路由、渲染） | [tui-architecture](tui-architecture/04-engineering/technical-design.md) | `crates/mako-tui/src/lib.rs` |
| 工具调用折叠、思考过程显示、复制 | [collapsible-tools](collapsible-tools/04-engineering/technical-design.md) | `crates/mako-tui/src/conversation.rs` |
| 下一句建议：模型预测用户下一句，灰字显示，Tab 采用（`/suggest`） | [prompt-suggestion](prompt-suggestion/04-engineering/technical-design.md) | `crates/mako-runtime/src/agent/suggestion.rs`、`control.rs`、`crates/mako-tui/src/editor.rs` |
| 鼠标滚轮与 F6 选择模式（滚轮始终滚动对话） | [mouse-wheel-scroll](mouse-wheel-scroll/04-engineering/technical-design.md) | `crates/mako-tui/src/lib.rs` |
| 多行输入（Shift+Enter / Ctrl+J / Alt+Enter / 行尾 `\` 换行，kitty 键盘协议） | [multiline-input](multiline-input/04-engineering/technical-design.md) | `crates/mako-tui/src/keyboard.rs`、`editor.rs`、`lib.rs` |
| API Key 凭证管理与模型切换 | [credentials-model-switching](credentials-model-switching/04-engineering/technical-design.md) | `apps/mako/src/secrets.rs`、`ui.rs`、`preferences.rs` |
| 发布、安装与自更新 | [cli-distribution](cli-distribution/04-engineering/technical-design.md) | `apps/mako/src/update.rs`、`install.sh`、`scripts/package_release.py` |

#### 质量保障

| 功能 | 技术方案 | 主要代码 |
|---|---|---|
| 真实模型冒烟测试 | [real-model-smoke](real-model-smoke/04-engineering/technical-design.md) | `scripts/smoke_real_model.py` |
| Terminal-Bench 2.0 评测（Harbor 适配器、静态二进制、云端代理）| [terminal-bench](terminal-bench/04-engineering/technical-design.md) | `scripts/terminal-bench/` |

## 问题复盘文章

按“现象 → 排查 → 根因 → 方案与取舍 → 验证 → 经验”讲具体问题的来龙去脉，适合学习排查思路。完整列表见 [articles/](articles/README.md)。

| 文章 | 问题 |
|---|---|
| [01 模型 ID 没过时，过时的是模型周围的“元数据”](articles/01-model-context-window.md) | 上下文预算按模型窗口、图片、提示词写模型名 |
| [02 给 Agent 加缓存命中率时，发现流式请求从来没拿到过 usage](articles/02-prompt-cache-hit-rate.md) | 缓存命中率、`include_usage` |
| [03 滚轮为什么会“滑出历史记录”](articles/03-mouse-wheel-scroll.md) | F6 选择模式、DECSET 1007 |
| [04 给编码 Agent 加联网：难的不是发 HTTP 请求](articles/04-web-search.md) | `web_search` / `web_fetch` |
| [05 “模型响应超过 16 MiB”](articles/05-model-output-limits.md) | 字节上限、摘要被思考截断 |
| [06 跑 Terminal-Bench 才发现：Mako 根本跑不了超过两分钟的任务](articles/06-terminal-bench-long-commands.md) | 进程组 `Drop` 杀掉后台任务、命令超时上限、工作区内绝对路径 |
| [07 Terminal-Bench 全量评测报告：68 道有效题通过 54 道，失败都去哪了](articles/07-terminal-bench-full-run.md) | 基准测试失败归因、评测环境与被测对象的区分 |

## 待修问题

- [2026-12-15 macOS 试用问题与截图](triage/2026-12-15-macos-preview/README.md)：响应中断、思考区抖动与显示上限、100 轮暂停。

## 开发与发布资料

| 文档 | 内容 |
|---|---|
| [architecture.md](architecture.md) | 多包架构、依赖边界、GUI 接入方向 |
| [macos-signing.md](macos-signing.md) | macOS 签名与公证操作 |
| `*/04-engineering/implementation-plan.md`、`code-review.md` | 早期功能的实施计划与评审记录 |
| `*/05-testing/` | 测试策略与测试报告 |
| `*/06-ops/` | 发布计划、发布说明、对账记录 |

最后三类是当时的记录，不随代码更新。了解现状请看技术方案。
