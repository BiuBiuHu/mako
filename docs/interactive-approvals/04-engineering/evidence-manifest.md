# 交互审批证据清单

## 0. 版本历史

| 版本 | 日期 | 变更内容 | 变更原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 本机实现和测试闭环 | 新权限入口 | 单仓库 |

## 1. 当前决策

基线 84082943658acc0408cd7344825bd4a8f5182817，feature 分支 feat/interactive-approvals。checkpoint 位于 work/checkpoints/interactive-approvals.{commit,patch}，变更前工作树干净。用户已授权修复和 GitHub 发布，沿用 opc-skills。

## 2. 环节核心内容

| 对象 / 追踪 | 证据 | 结果 |
|---|---|---|
| REQ-APPROVAL-001..004 单测/回归 | work/approval-tests.log；runtime.rs / protocol.rs / approvals.rs | 53 passed，1 显式 ignored |
| REQ-APPROVAL-001..004 真终端与真实文件 | scripts/acceptance_approvals.py；work/approval-pty.log；05-testing/evidence/*.txt、result.json | PASS，8 fixture 请求，禁止文件不存在 |
| SDK/Runtime/CLI 兼容 | Clippy、fmt、headless/runtime check | PASS |
| 本地可执行产物 | work/approval-build.log；dist/han-agent | release 构建；根入口不调用 Cargo |
| Key/模型/原 TUI 相邻回归 | scripts/acceptance_tui.py；work/tui-acceptance/summary.json | PASS；原生 Keychain fixture 清理 |
| 视觉复核与约束 | code-review.md；05-testing/test-report.md | 独立审批面板、完整审阅、默认拒绝 |
| GitHub / CI / 默认分支 | 关联 Code PR 的 head、Actions、merge 状态；work/interactive-approvals-delivery.json | 以最终远端状态及该本机核销文件为准 |

交付核销将记录候选/merge commit、最终二进制 SHA256、PR/CI 地址、本地 main 与 origin/main 一致性及 worktree 列表。无云服务、收费调用、数据库、迁移、域名或生产发布。

## 3. 未解决问题

真实供应商模型请求未执行；自动化是本地 fixture，不能作为真实模型质量通过证据。
