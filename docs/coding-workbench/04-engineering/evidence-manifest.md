# Coding Workbench 证据清单

## 0. 版本历史

| 版本 | 日期 | 内容 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-10 | 功能、源代码与本机产物核销 | 用户要求按 OPC 完成所有问题和项目扩展 | 单仓库四包 |

## 1. 当前决策

基线 ec93c50478341ad0f4edbf37ca1e0bb4a7e67c82，分支 feat/coding-workbench，版本 0.3.0。用户已授权实现并沿用先前 GitHub 发布授权。新需求从 main ff-only 同步后创建，初始唯一用户文件 qwen-intro.html 原样保留；保存点 work/checkpoints/coding-workbench/。

## 2. 证据与结果

| 命令 / 场景 | 证据 | 结果 |
|---|---|---|
| 初始 UI 审查复现 | work/ui-audit/13108-1796832938/ | 确认历史未渲染、退出 7 仍显示完成、多行编辑/焦点缺口 |
| cargo test --workspace --locked | work/workbench-tests.log | 67 passed，1 显式 ignored |
| fmt / Clippy / diff check | work/workbench-clippy.log；git diff --check | 通过 |
| headless/runtime 独立检查 | work/workbench-headless.log | 通过，核心不引入 TUI |
| release / ./han-agent --version | work/workbench-build.log；dist/han-agent | 0.3.0，本地启动不调用 Cargo |
| 新工作台真实 PTY | scripts/acceptance_workbench.py；work/workbench-pty.log；work/workbench-acceptance/ | 9 fixture 请求，实际文件、失败命令、技能与子代理、流式、恢复、导出、权限、来源 |
| 原交互审批 PTY | scripts/acceptance_approvals.py；work/workbench-approval-pty.log | 8 fixture 请求，once/session/拒绝/取消/重启清除权限 |
| 原 TUI 功能回归 | scripts/acceptance_tui.py；work/workbench-tui-pty.log | Keychain 更新/冷启动、模型历史、Markdown、滚动、忙时拒绝、退出恢复 |
| 精选终端文本 | ../05-testing/evidence/ | 工具失败详情、子代理审批、窄屏；原 ANSI/cells 保留于 work |
| 用户文件保护 | qwen-intro.html 与 checkpoint SHA256 | 298294947c00da3d310be22237fb1558451c8ed4572216579880f5ecc010b54c，两份一致 |
| PR / CI / 源码树 / 产物映射 | 关联 GitHub Code PR、Actions、work/coding-workbench-delivery.json | 以最终核销文件和 PR 状态为准 |

最终核销文件记录候选 commit、main merge commit、PR/CI 链接、dist SHA256、candidate/main tree 比较、worktree 与用户文件保留结果。没有云服务、数据库迁移、额外工作树或生产 Release Train；只更新源码和本地二进制。

## 3. 未解决问题

真实厂商模型质量及非本机系统测试范围详见测试报告；不得从本地 fixture 推定线上账户可用。
