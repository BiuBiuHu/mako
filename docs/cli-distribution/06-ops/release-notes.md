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
