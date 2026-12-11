# 分发测试报告

## 当前主干候选验证（2026-12-11）

本次目标为合入 main，Code PR #4：<https://github.com/BiuBiuHu/codingAgent/pull/4>。当前发行范围仅 macOS Apple Silicon；下文五平台记录保留为历史，不再作为当前门禁。测试使用本机原生 aarch64 工具链、release 二进制、临时目录和 loopback 模型 fixture，不调用付费模型。

| 检查 | 结果 | 本地证据 |
|---|---|---|
| cargo fmt --all --check | 通过 | 命令退出码 0 |
| cargo clippy --workspace --locked --all-targets -- -D warnings | 通过 | work/main-readiness-clippy.log |
| cargo test --workspace --locked | 125 passed，0 failed，1 ignored | work/main-readiness-tests.log |
| ./scripts/build.sh | release 构建通过 | work/main-readiness-build.log |
| CLI 无 TUI feature / 独立 Runtime 检查 | 通过 | work/main-readiness-headless.log、main-readiness-runtime.log |
| scripts/test_distribution.py --binary dist/mako | 安装、故障保留旧程序、非支持平台拒绝通过 | work/main-readiness-install.log |
| acceptance_launch.py | 默认新会话、保留模型、显式恢复和历史保留通过 | work/main-readiness-launch.log |
| acceptance_approvals.py / acceptance_workbench.py | 审批、真实工具、子代理、长列表模型切换与冷启动通过 | work/main-readiness-approvals.log、main-readiness-workbench.log |
| acceptance_planning.py / acceptance_init.py | 计划只读、批准执行、指令初始化通过 | work/main-readiness-planning.log、main-readiness-init.log |
| acceptance_steering.py / acceptance_context.py | 运行中插话、等待动画、上下文占用通过 | work/main-readiness-steering.log、main-readiness-context.log |
| smoke_real_model.py --self-test | 7 个本地自测场景通过 | work/main-readiness-smoke.log |
| YAML / shell / Python / diff 检查 | 四个 workflow 仅 workflow_dispatch；语法与 diff 通过 | 本地检查退出码 0 |

唯一 ignored 为显式创建/删除原生 Keychain fixture 的既有单测，本次未主动操作用户凭证。无真实厂商 API 验证；模型列表维护来源和适用范围见 README。用户的 cuda-intro.html、mako-intro.html、qwen-intro.html 不纳入候选。

状态：本地主干归并验收通过；GitHub Actions 不触发。完整本地发版脚本已在干净 worktree 的 7bda7b349283334accc382d1ad9a75320ac3d706 上通过，生成并验证五个资产，日志为 work/main-readiness-local-release.log；正式 Release、实际网络安装与更新仍属后续发布步骤，不因合入主干标记完成。

## 版本历史
v1 · 2026-12-10 · 本地测试记录；CI/正式下载待回填。

## 当前决策
以下为 2026-12-10 历史记录；当前门禁以本文首节与当前发布方案为准。

本地 cargo test --workspace --locked：69 passed、1 ignored（既有 macOS 原生凭证测试）。fmt 与 Clippy -D warnings 通过。updater 真实 loopback HTTP 验证授权头、损坏/缺包/非法来源/401、404 处理与令牌脱敏；安装器将使用实际 release 二进制和隔离 HOME/PATH，故障时对比旧文件字节。完整五平台/安装/升级/PTY/线上探针结果待后续更新。

## v2 Mako 改名与兼容回归
2026-12-10：本地 workspace 71 passed、1 ignored；fmt/Clippy/headless/release 构建通过。新增旧偏好/旧会话路径只读迁移与旧 skills 加载、Mako 优先级回归。Mako 实际二进制安装（不带 Cargo 的 PATH）、默认 TUI 启动、交互审批、工作台完整 fixture/PTY 通过。上一轮 commit 1ca88f1 的四个 Unix 平台全部通过；Windows Rust/Job Object 测试通过但安装 fixture 失败（作用域遮蔽），已修正，等待当前 Mako 五平台 CI，不用旧品牌的成功替代本候选验证。

## Windows PowerShell 5.1 真实回归失败与修复
Mako 候选 81a9917 的 Windows 初装通过、重复安装失败：.NET Framework File.Replace 第三个空参数被 PowerShell 绑定为空字符串，出现 The path is not of a legal form。改用临时备份路径，旧文件在原子替换成功后随临时目录清理，等待最终候选复验。四个平台 Unix 全部通过不替代 Windows 门禁。
