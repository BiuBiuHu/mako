## Mako 0.4.0

产品正式命名为 **Mako**，命令 `mako`。Rust 包统一为 mako-sdk / mako-runtime / mako-tui / mako；旧 .han-agent 配置、会话和系统凭证兼容读取，新项目配置为 .mako，仓库 URL 不变。

首次提供无需 Rust 的安装与升级：

- macOS Apple Silicon / Intel、Linux ARM64 / x64、Windows x64 预编译程序和压缩包。
- Unix / PowerShell 一键安装、用户目录与 PATH 配置、自定义目录和固定版本。
- `mako` 无参数进入 TUI；`mako update --check` 检查、`mako update` 升级；`--version 0.4.0 --force` 重装或显式回滚。
- SHA-256 完整性检查、精确源码与平台 manifest；失败保留旧程序，不修改会话、模型配置或 API Key。
- 保留 0.3 的流式对话、交互审批、模型切换、项目 skills/rules/subagents 与 AGENTS.md。

当前仓库私有，下载需要仓库访问权；Unix 安装器使用已授权 GitHub CLI，Windows 和内置 updater 也支持 GH_TOKEN/GITHUB_TOKEN。安装方式见 README 和 docs/installation.md。

Linux 需 glibc 2.35+；macOS 11+；Windows 10/11 x64。凭证库依赖和未签名说明见安装文档。GUI、musl、32 位和 Windows ARM 不在此版本范围。
