# Mako

Mako 是一个在终端里运行的 AI 编码助手。它能读代码、改文件、跑测试，也能恢复上次会话。交互模式默认会在写文件或执行命令前征求许可。

## 安装

当前发行版支持 **Apple 芯片 Mac（macOS 11+）**，无需安装 Rust 或登录 GitHub。[官网下载](https://biubiuhu.github.io/mako/) · [安装与升级](docs/installation.md)

## 快速开始

```sh
cd /path/to/project
mako
```

首次启动时，按提示配置模型和 API Key。进入后可用 `/help` 查看命令，或用 `/model` 切换模型。

## 文档

- [项目指令、Skills、Rules 和 Subagents](docs/project-customization.md)
- [架构与 Runtime 协议](docs/runtime-protocol.md)
- [发布与测试](docs/cli-distribution/06-ops/release-plan.md)
- [macOS 签名与跨版本钥匙串验收](docs/macos-signing.md)

[MIT License](LICENSE)
