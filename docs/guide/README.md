# Mako 使用手册

写给使用 Mako 的人：怎么装、怎么接模型、日常怎么用、出了问题怎么查。想知道背后的原理，看[原理](../concepts/README.md)；想了解内部实现，看[文档总览](../README.md)。

## 从这里开始

| 你想做什么 | 看哪篇 |
|---|---|
| 第一次使用，从安装到完成第一个任务 | [快速上手](getting-started.md) |
| **换 API 地址（endpoint）、换模型、填密钥** | [配置模型](models.md) |
| 修 bug、重构、审查时怎么提要求 | [常见任务怎么做](workflows.md) |
| 熟悉终端界面：输入、审批、撤销、会话、快捷键 | [日常使用](daily-use.md) |
| 先出计划再动手、让它自己干到底、多个代理并行 | [工作模式](modes.md) |
| 在脚本或 CI 里调用 | [脚本与自动化](automation.md) |
| 查配置项、环境变量、文件放在哪里 | [配置参考](configuration.md) |
| 报错了，或者行为和预期不一样 | [常见问题](troubleshooting.md) |

## 用熟之后

不必一次读完。遇到下面的疑问时，花几分钟看对应的原理，比记住一堆规则更有用：

| 疑问 | 看哪篇 |
|---|---|
| 它到底是怎么干活的 | [Mako 是怎么工作的](../concepts/how-mako-works.md) |
| 为什么越聊越贵，为什么会忘记之前说的 | [上下文与费用](../concepts/context.md) |
| 点了“允许”会有什么后果 | [权限与安全](../concepts/permissions-and-safety.md) |
| 关掉或崩溃之后还能不能接着做 | [会话、中断与恢复](../concepts/sessions.md) |

## 扩展 Mako

先看[扩展机制怎么选](../concepts/extending.md)，再看具体的手册。

| 你想做什么 | 看哪篇 |
|---|---|
| 告诉 Mako 项目约定，添加可复用的技能和子代理 | [项目定制](../project-customization.md) |
| 让 Mako 联网搜索、读网页 | [联网搜索](../web-search.md) |
| 连接外部工具，如 GitHub、数据库、内部 API | [MCP 服务器](../mcp.md) |
| 在固定时机自动运行命令，如改完文件就格式化 | [Hooks](../hooks.md) |
| 查自定义供应商的全部字段和高级写法 | [自定义模型供应商](../custom-providers.md) |
| 升级、回退、卸载 | [安装与升级](../installation.md) |
