# Mako 0.9.0

适用于 Apple Silicon Mac（macOS 11+）。已有用户可在正式发布后运行 `mako update`。

- 模型上下文预算跟随模型窗口，提示词标注当前模型，DeepSeek Flash 支持图片输入（#35）。
- 在状态栏和 `/context` 查看提示词缓存命中率，前提是供应商返回缓存用量（#36）。
- 修复选择模式下鼠标滚轮误翻输入历史（#37）。
- 新增可配置的网页搜索和网页读取工具（#38）。
- 修复长回复将流式事件包装误计入大小上限，以及压缩摘要截断时的恢复（#39）。

## English

For Apple Silicon Macs (macOS 11+). After publication, existing users can run `mako update`.

- Model-aware context budgets, model identification in prompts, and DeepSeek Flash image input.
- Prompt-cache hit rates in the status bar and `/context` where the provider reports cache usage.
- Mouse-wheel scrolling stays in the conversation in selection mode.
- Configurable web search and page fetching.
- Corrected long-stream size accounting and recovery from truncated compaction summaries.

---

# Mako 0.6.0

macOS Apple Silicon（macOS 11+）版本，支持会话恢复、文件撤销和 Developer ID 签名。

- 输入 `/new` 后直接继续打字。新会话清空旧工具详情、草稿和交互授权，保留原会话文件。
- `/resume` 可选最近 50 个项目会话。按方向键选择，Enter 恢复，Esc 取消。不同模型请先按 F2 切换。
- 覆盖文件前查看新旧差异，`/undo` 可逐次撤销本会话最近 10 次文件写入或编辑。文件已变化时停止操作。Shell 命令不在撤销范围内。
- 系统凭证库无法读取时可以重试。首次从临时签名切换可能需重新授权读取原钥匙串条目。
- 程序使用固定的 Developer ID 签名。新安装器与更新器执行下载文件前会验证来源，显式回滚旧版需匹配对应历史摘要。

升级请执行 `mako update`，安装见 [Mako 官网](https://biubiuhu.github.io/mako/)。

## Mako 0.5.1

修复部分模型流式响应将连续思考切成许多短片段的问题，继续支持 macOS Apple Silicon（macOS 11+）。

- SDK 忽略空正文和空思考进度片段；TUI 在真正出现非空白正文前保持同一思考块。
- 修复 Qwen 兼容流在思考期间反复发送空 content 时，界面显示大量“思考 · 3 字”的问题。
- 保留完整思考字数、展开查看与同模型回放；分片工具参数、usage-only 块和最终回答继续正常处理。
- 保留 0.5.0 的工具折叠、Ctrl+O、F6 选择复制和 `/copy`。

安装与升级：https://biubiuhu.github.io/mako/ 。已有安装可执行 `mako update`。
本版本未进行 Developer ID 签名与公证，安装与更新不修改系统安全设置。

---

## Mako 0.5.0

新增工具调用折叠、思考过程实时显示和回答复制，继续支持 macOS Apple Silicon（macOS 11+）。

- 工具调用默认折叠为一行，直接显示状态、命令或路径及失败摘要；Ctrl+O 展开/收起详情，F5 查看完整输出。
- 流式服务返回的 reasoning_content / reasoning 可见思考会实时显示，正文或工具执行开始后折叠。该能力取决于所选服务是否返回这些字段。
- F6 进入终端原生选择模式，可拖选复制；再按 F6 恢复鼠标滚轮操作。
- `/copy` 通过 OSC 52 复制当前会话最后一条回答；终端不支持时可使用 F6。新会话不会复制旧会话的回答。
- SDK 新增带默认实现的 complete_streaming 和 StreamDelta，保持已有 provider 实现兼容；Runtime 增加 ReasoningDelta 进度事件。
- 保留 0.4.1 的任务暂停继续、空闲超时、审批与中断行为。

安装与升级：https://biubiuhu.github.io/mako/ 。已有安装可执行 `mako update`。
本版本未进行 Developer ID 签名与公证，安装与更新不修改系统安全设置。

---

## Mako 0.4.1

修复终端交互与长任务稳定性，继续支持 macOS Apple Silicon（macOS 11+）。

- `$` 开头的内容按普通消息处理；显式调用技能请使用 `/skill NAME TASK`。
- 默认模型调用上限从 30 调整为 100；达到上限后暂停，TUI 空输入按 Enter 或使用 `/retry` 从当前状态继续，不重复发送原任务。
- 长流式输出使用空闲超时，持续收到数据时不再受整轮 180 秒限制。
- 模型只有思考、没有正文时自动重试一次，并提供可继续的提示。
- 运行中限制会改变任务状态的斜杠命令，保留草稿；错误提示区分凭证、限流与网络问题。
- 中断时保留已经输出的内容；运行中 Ctrl+Q 需在 2 秒内再次按下才退出。
- 审批默认选中“仅本次允许”，会话级授权仍需手动选择；新请求重置选项。
- 单次命令暂停时返回非零退出码，JSON 输出增加 `paused`；Runtime 协议新增 `continue`。

安装与升级：https://biubiuhu.github.io/mako/ 。已有安装可执行 `mako update`。
本版本未进行 Developer ID 签名与公证，安装与更新不修改系统安全设置。

---

## Mako 0.4.0

产品正式命名为 **Mako**，命令 `mako`。Rust 包统一为 mako-sdk / mako-runtime / mako-tui / mako；旧 .han-agent 配置、会话和系统凭证兼容读取，新项目配置为 .mako，仓库 URL 不变。

本次整合的编码能力：

- grep 正则检索与 glob 文件查找、上下文自动压缩和 /compact。
- 多步骤待办、/plan 只读调研与 /approve 执行、/init 项目指令初始化。
- 任务运行中插话、上下文占用与 /context 明细、等待动画与取消提示。
- 默认启动新会话并保留模型选择，显式 --session / --resume 恢复历史。
- F2 支持同厂商多模型选择、自定义 models 列表及冷启动记忆，更新五家官方入口预设；Qwen3 不发送 Qwen4 专用摘要参数。

首次提供无需 Rust 的安装与升级：

- 仅提供 macOS Apple Silicon 预编译程序和压缩包，系统要求 macOS 11+。
- macOS 一键安装、用户目录与 PATH 配置、自定义目录和固定版本。
- `mako` 无参数进入 TUI；`mako update --check` 检查、`mako update` 升级；`--version 0.4.0 --force` 重装或显式回滚。
- SHA-256 完整性检查、精确源码与平台 manifest；失败保留旧程序，不修改会话、模型配置或 API Key。
- 保留 0.3 的流式对话、交互审批、模型切换、项目 skills/rules/subagents 与 AGENTS.md。

当前仓库私有，下载需要仓库访问权；安装器使用已授权 GitHub CLI；内置 updater 也支持 GH_TOKEN/GITHUB_TOKEN。安装方式见 README 和 docs/installation.md。

发行包在 Apple Silicon Mac 本地构建并验收，Actions 仅保留手动入口。Intel Mac、Linux、Windows 和 GUI 暂不在发行范围。未签名说明见安装文档。

官网与公开下载：https://mako-code.cgj9m4xyjr.chatgpt.site 。官网可匿名下载 Apple Silicon 压缩包与校验文件；源码仓库保持私有。普通用户可从官网覆盖安装新版，内置 update 仍需要 GitHub 仓库访问权限。
