# TUI 客户端联调记录

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 本轮执行与验证记录 | 完成用户报告的 TUI 使用问题 | 本地 Rust 多包项目 |

## 1. 当前决策

客户端专项适用：桌面终端 TUI，macOS Release 二进制，真实 PTY。本轮无 Web/App/小程序/MyGo 窗口，也没有 Preview/Production 服务部署。

## 2. 联调矩阵

| 客户端/依赖 | 运行形态 | 路径 | 结果 | 证据 |
|---|---|---|---|---|
| TUI | Release launcher、无 Cargo PATH | Key→HTML任务→滚动→/model→/key→取消→冷启动 | 通过 | evidence/01～09、summary.json |
| Runtime/SDK | 真实 Rust 异步任务与工具 | write/read/run_command→session | 通过 | test-report、脱敏 fixture 请求 |
| macOS Keychain | native API | 保存/更新/冷读取/删除测试条目 | 通过 | cold-start 快照与显式 native 用例 |
| 模型 API | loopback fixture 随机端口 | Authorization、工具往返、跨模型历史 | 契约通过；非真实供应商 | summary.json |

## 3. 环境、失败与边界

fixture 配置只含专用 provider 名和 localhost，不复用用户生产 Key。客户端发起的模型请求由 SDK 使用配置 endpoint；文件写入只在独立 workspace。构建、会话与凭证存储无云服务依赖。系统库错误不会泄漏 keyring 原始 bytes。详细失败归因/复验见 evidence manifest。

## 4. 未解决问题

真实模型、非 macOS 系统凭证实机未跑；无假通过或阻止付费请求的绕过行为。用户可通过提供自己的 Key 使用真实模型，但本报告不替其作质量承诺。
