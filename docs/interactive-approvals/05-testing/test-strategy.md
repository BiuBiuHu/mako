# 交互审批测试策略

## 0. 版本历史

| 版本 | 日期 | 变更内容 | 变更原因 | 影响 |
|---|---|---|---|---|
| v0.1 | 2026-12-09 | 审批契约、工具副作用与终端交互用例 | 新增权限审批入口 | Runtime / SDK / TUI / sidecar |

## 1. 当前决策

先测审批边界与真实文件副作用，再跑受影响协议和 TUI 回归。最终 workspace / Clippy / headless 检查用于跨包公共 API 变更。终端验收使用本地 fixture 模型和临时目录，保留真实编译后二进制、PTY、工具执行、会话恢复和终端状态；不调用真实模型或写入用户凭证库。

## 2. 环节核心内容

| 需求 | 系统 / case | 方法与断言 | 证据 |
|---|---|---|---|
| REQ-APPROVAL-001 | Runtime / TC-001 先审批再写入 | 初始 false 权限；先断言文件不存在，允许后内容完全一致；一次授权后第二次仍询问 | runtime.rs approvals_gate_side_effects...；PTY write-review |
| REQ-APPROVAL-002 | TUI / TC-002 参数审阅与选择 | 超一屏 HTML 内容 PgDn+滚轮可见末行；path 优先；默认拒绝，选中后未确认不写入；小窗口不能允许 | ApprovalView renderer、PTY 01/02/07 |
| REQ-APPROVAL-002 | Runtime+TUI / TC-003 会话范围 | 写入 AllowSession 后第二个写入免询问；Shell 仍询问；下一任务继续写入；重启并 resume 重新询问 | session_grants...；PTY 03/04/07 |
| REQ-APPROVAL-003 | Runtime+TUI / TC-004 拒绝与取消 | Deny/Esc 不执行；相同操作重试自动拒绝；Ctrl+C/退出等待态不落盘，所有 tool ID 配对且可继续任务 | denial_suppresses...、closing_or_dropping...；PTY 05/06 |
| REQ-APPROVAL-003 | Runtime+JSONL / TC-005 过期响应 | 错 run/id、重复、取消后响应 accepted=false；完整 snapshot 可恢复审批；stdout 仅 JSONL | protocol.rs jsonl_interactive_approval... |
| REQ-APPROVAL-004 | SDK / TC-006 兼容与限制 | 预授权免询问；批准后仍拒绝越界/.git；默认无交互 CLI 原样拒绝未授权工具 | preauthorized_capability... + 原 SDK/CLI 回归 |
| REQ-APPROVAL-004 | Runtime+TUI / TC-007 生命周期 | 授权不保存至会话，取消补齐结果；宿主释放不挂起；终端退出恢复原模式；启动 PATH 无 Cargo | Runtime tests + PTY fixture |

运行命令：`cargo test --workspace --locked`、`cargo clippy --workspace --locked --all-targets -- -D warnings`、`cargo fmt --all --check`、headless/runtime cargo check、`./scripts/build.sh`、`work/qa-venv/bin/python scripts/acceptance_approvals.py --binary dist/han-agent`。既有 `acceptance_tui.py` 复验模型切换/Key/滚动/Markdown。

CI Linux + macOS Intel 同样执行审批 PTY fixture；失败上传证据。新用例不得只检查事件而忽略实际文件与配对结果。原生 Keychain 的测试沿用既有专用 fixture 隔离，审批 fixture 本身不写 Keychain。

## 3. 未解决问题

真实终端输入体验由本机 PTY 验收，未声明覆盖所有终端模拟器；真实供应商模型的遵守拒绝行为不在 fixture 证明范围内。
