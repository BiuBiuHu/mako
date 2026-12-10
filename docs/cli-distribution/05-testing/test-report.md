# 分发测试报告

## 版本历史
v1 · 2026-12-10 · 本地测试记录；CI/正式下载待回填。

## 当前决策
DIST-001～005 为正式发布门禁；未验证五平台与实际下载前不发布草稿。

本地 cargo test --workspace --locked：69 passed、1 ignored（既有 macOS 原生凭证测试）。fmt 与 Clippy -D warnings 通过。updater 真实 loopback HTTP 验证授权头、损坏/缺包/非法来源/401、404 处理与令牌脱敏；安装器将使用实际 release 二进制和隔离 HOME/PATH，故障时对比旧文件字节。完整五平台/安装/升级/PTY/线上探针结果待后续更新。

## v2 Mako 改名与兼容回归
2026-12-10：本地 workspace 71 passed、1 ignored；fmt/Clippy/headless/release 构建通过。新增旧偏好/旧会话路径只读迁移与旧 skills 加载、Mako 优先级回归。Mako 实际二进制安装（不带 Cargo 的 PATH）、默认 TUI 启动、交互审批、工作台完整 fixture/PTY 通过。上一轮 commit 1ca88f1 的四个 Unix 平台全部通过；Windows Rust/Job Object 测试通过但安装 fixture 失败（作用域遮蔽），已修正，等待当前 Mako 五平台 CI，不用旧品牌的成功替代本候选验证。

## Windows PowerShell 5.1 真实回归失败与修复
Mako 候选 81a9917 的 Windows 初装通过、重复安装失败：.NET Framework File.Replace 第三个空参数被 PowerShell 绑定为空字符串，出现 The path is not of a legal form。改用临时备份路径，旧文件在原子替换成功后随临时目录清理，等待最终候选复验。四个平台 Unix 全部通过不替代 Windows 门禁。
