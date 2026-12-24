# Mako

Mako 是一个在终端里运行的 AI 编码助手。它能读代码、改文件、跑测试，也能恢复上次会话。交互模式默认会在写文件或执行命令前征求许可。

## 安装

当前发行版支持 **Apple 芯片 Mac（macOS 11+）**，无需安装 Rust 或登录 GitHub。[官网下载](https://biubiuhu.github.io/mako/) · [安装与升级](docs/installation.md) · [更新日志](https://biubiuhu.github.io/mako/changelog.html)

## 快速开始

```sh
cd /path/to/project
mako
```

首次启动时，按提示填写 API Key。进入后可用 `/help` 查看命令，或用 `/model` 切换模型。

**[使用手册](docs/guide/README.md)**：[快速上手](docs/guide/getting-started.md) · [配置模型、API 地址和密钥](docs/guide/models.md) · [常见任务](docs/guide/workflows.md) · [日常使用](docs/guide/daily-use.md) · [工作模式](docs/guide/modes.md) · [脚本与自动化](docs/guide/automation.md) · [常见问题](docs/guide/troubleshooting.md)

## 自定义模型供应商

除了内置的千问、DeepSeek、GLM、Kimi、MiniMax，还可以接入任意 OpenAI 兼容或 Anthropic 兼容的服务。运行 `mako init --user` 生成 `~/.mako/config.toml`，按示例加一个 `[providers.名字]`（`base_url`、`protocol`、`api_key_env`、`model`），之后每次启动自动加载，F2 里就能选。`mako providers` 查看结果。分步说明见[配置模型](docs/guide/models.md)，全部字段见[自定义模型供应商](docs/custom-providers.md)。

## 通过 magpie 使用模型

已安装并运行 [magpie](https://github.com/yetone/magpie) 时，`mako tui --provider magpie` 直接使用 magpie 里的模型，不用写配置、不用填 Key：模型列表和上下文窗口从本机网关读取，F2 可以切换。详见[技术方案](docs/magpie/04-engineering/technical-design.md)。

## 工作区会话

- `/new` 开始空白会话。`/resume` 列出当前项目最近 50 个其他非空会话，按 ↑↓ 选择、Enter 恢复、Esc 取消。不同模型先按 F2 切换。自定义目录中的会话仍用 `mako tui --session 路径 --resume` 恢复。
- 新建或恢复会话会清空上次对话的工具详情、输入历史、撤销记录及交互授权。启动时通过命令行明确授予的权限继续有效，除非已用 `/permissions reset` 撤销。
- 覆盖已有文本文件时，审批窗口会显示新旧差异。输入 `/undo` 可查看最近一次文件写入或编辑，按 Y 确认或 Esc 取消。最近 10 次变更只保存在本次会话的内存中。撤销新建文件会删除该文件，撤销覆盖会恢复原内容。文件内容被其他操作修改后，撤销会停止。Shell 命令和外部操作不在撤销范围内。
- 系统凭证库无法读取时，按 Enter 重试、F3 手动输入新 Key 或 Esc 取消。此时原凭证保持不变。

## 图片输入

支持视觉的模型（默认的 qwen4-max 即可）可以看图：把图片文件拖进终端、粘贴图片路径、按 Ctrl+V（Windows Terminal 下用 Alt+V）粘贴剪贴板截图，或输入 `/image 路径`；附件显示在输入框下边框，空输入框按 Backspace 删除最后一张。模型也会用 `view_image` 工具自己打开工作区里的图片。非交互模式用 `mako run --image a.png "这个报错是什么意思"`。Linux 读剪贴板需要 `wl-clipboard` 或 `xclip`。其他厂商的视觉模型在配置里用 `vision_models` 声明，详见[技术方案](docs/image-input/04-engineering/technical-design.md)。

## 团队模式

输入 `/team 任务描述`，让主代理安排最多四名队友并行工作，共享任务列表和消息。输入 `/team status` 查看分工，`/team off` 解散团队。队友的模型调用会产生额外用量。详见[团队模式技术方案](docs/agent-team/04-engineering/technical-design.md)。

## Code Mode

用 `/code` 或启动参数 `--code-mode` 开启。模型可以用 JavaScript 批量调用工具和 MCP，在脚本内过滤、汇总结果。脚本中的写入、命令和 MCP 调用沿用当前权限和审批设置。输入 `/code off` 关闭。详见 [Code Mode 技术方案](docs/code-mode/04-engineering/technical-design.md)。

## 联网搜索

模型可以用 `web_search` 搜索、用 `web_fetch` 读取网页（转成 Markdown），查新版 API、报错信息和依赖文档。读网页无需配置；搜索需要设置 `BOCHA_API_KEY`（博查，国内推荐）、`TAVILY_API_KEY` 或 `BRAVE_SEARCH_API_KEY` 之一。每次联网前会请求审批，非交互模式加 `--allow-web`。默认禁止访问内网地址。详见[使用手册](docs/web-search.md)。

## 目标模式

`/goal 目标描述` 让 Mako 自主地一轮接一轮推进，直到目标达成（模型附上证据）、确实受阻、或用完轮数/token 预算，不用反复输入“继续”。目标要写成可验证的结果，例如 `/goal --turns 10 tests/auth 下的测试全部通过，cargo clippy 无警告`。`/goal` 查看进度，`/goal pause` 本轮结束后暂停，Esc 立即中断，`/goal resume` 继续，`/goal clear` 清除。非交互模式：`mako run --goal --allow-write --allow-shell "目标"`。无人值守时建议提前授予需要的权限，否则会停在审批上。详见[技术方案](docs/goal-mode/04-engineering/technical-design.md)。

## 文档

- [使用手册](docs/guide/README.md)：安装、配置模型、日常使用、常见问题
- [原理](docs/concepts/README.md)：Mako 怎么工作、费用从哪来、权限管到哪里
- [文档总览与学习路线](docs/README.md)：全部文档，以及每个功能的详细技术方案
- [项目指令、Skills、Rules 和 Subagents](docs/project-customization.md)
- [自定义模型供应商](docs/custom-providers.md)
- [MCP 服务器](docs/mcp.md)
- [联网搜索与网页读取](docs/web-search.md)
- [架构与 Runtime 协议](docs/runtime-protocol.md)
- [发布与测试](docs/cli-distribution/06-ops/release-plan.md)
- [macOS 签名与跨版本钥匙串验收](docs/macos-signing.md)

[MIT License](LICENSE)
