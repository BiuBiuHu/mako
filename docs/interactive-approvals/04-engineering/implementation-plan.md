# 交互式权限审批实施计划

## 0. 版本历史

| 版本 | 日期 | 变更内容 | 变更原因 | 影响 |
|---|---|---|---|---|
| v0.1 | 2026-12-09 | Runtime 审批与 TUI 操作面板 | 用户要求无需重启授权 | SDK / Runtime / TUI / JSONL |

## 1. 当前决策

用户已授权实现并沿用 opc-skills implementation-loop。feature: interactive-approvals。
REQ-APPROVAL-001：TUI 默认按需询问写文件和命令权限，无需重启。
REQ-APPROVAL-002：显示完整工具参数，支持仅本次、会话同类授权、拒绝，默认拒绝。
REQ-APPROVAL-003：拒绝/取消不执行待审批操作；旧 run/id 和重复回复不能授权新操作。
REQ-APPROVAL-004：Runtime 契约可供未来 GUI 使用；会话授权不持久化，读操作无需审批。

## 2. 环节核心内容

基线 main 8408294；工作树变更前为空，保存点 work/checkpoints/interactive-approvals.{commit,patch}。
在 feat/interactive-approvals 分支实施：SDK 保留路径校验并提供受控执行入口；Runtime 使用 oneshot 等待审批，带 run_id/approval_id；TUI 弹层展示实际参数、独立滚动与选择后确认。允许会话授权只覆盖当前 capability，不跨进程保存。拒绝相同操作在本任务内不重复打扰。CLI run/chat 继续使用已有预授权参数，serve --ask-permissions 显式启用交互契约。

执行顺序：Runtime/SDK → TUI → 单测与 JSONL 回归 → 实际 PTY 交互验收 → 发布二进制与 GitHub PR/CI。
验证覆盖真实临时目录副作用、授权作用域、取消、过期回复、会话恢复与终端恢复；模型使用本地 fixture，不冒充真实模型能力验证。
防腐化约束：TUI 不直接执行工具；SDK 不依赖 UI；授权决定不由模型文本触发；旧的默认 CLI 不隐式等待审批；路径/符号链接等限制不能因审批绕过。
失败时先定位最小失败用例，修复后复验失败及相关范围。回滚可恢复基线源码并重新构建 dist，授权不涉及持久数据迁移。

## 3. 未解决问题

实现与本机验收已完成，结果见 ../05-testing/test-report.md；本轮不引入 OS 沙箱或跨进程持久授权。
