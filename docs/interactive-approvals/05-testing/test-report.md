# 交互审批测试报告

## 0. 版本历史

| 版本 | 日期 | 变更内容 | 变更原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 本机功能、终端、协议与回归结果 | 交互审批完成 | SDK / Runtime / TUI / CLI |

## 1. 当前决策

本机验收通过。53 项 workspace 测试通过，1 项原生 Keychain 单测保持显式 ignored（现有完整 TUI PTY 已实际验证原生存储和冷启动）。fmt、Clippy -D warnings、headless/runtime 独立 check、release 构建通过。Linux/macOS CI 以关联 Code PR 精确候选的 Actions 记录为准。

## 2. 环节核心内容

环境：macOS ARM，本机终端 130×32；Ratatui TestBackend 另测 120×32、80×24、60×18、20×8、2×2。审批 fixture 使用临时目录、loopback HTTP、假环境变量 Key，无真实 API/费用/审批 fixture Keychain 写入。

| 追踪 | 实际结果与证据 |
|---|---|
| REQ-APPROVAL-001 / TC-001 | PASS；待审批时文件不存在；仅本次批准后写入完整 HTML；下一次 edit_file 再次弹框。runtime.rs + evidence/01-write-review.txt |
| REQ-APPROVAL-002 / TC-002 | PASS；默认选拒绝，按 1 只选中不执行，Enter 才确认；长参数完整 97 行可查看末尾；原始控制字符显式转义；窄屏不允许未展示操作。evidence/02-review-bottom.txt + ApprovalView tests |
| REQ-APPROVAL-002 / TC-003 | PASS；文件会话授权覆盖后续写入及下一任务，Shell 仍单独询问；恢复会话后写入重新询问。evidence/04-shell-deny.txt、07-restart-deny-default.txt |
| REQ-APPROVAL-003 / TC-004 | PASS；Deny/Esc 后命令无副作用；不同 JSON 空白/字段顺序的相同请求不反复打扰；后续会话允许也不能覆盖同一任务内明确拒绝的操作。Ctrl+C 和 Ctrl+Q 等待态退出无副作用、结果配对完整，下一任务能继续 |
| REQ-APPROVAL-003 / TC-005 | PASS；JSONL 真子进程测试覆盖 request、snapshot、approve、旧 run、重复响应和实际文件写入；取消后 approve 不生效 |
| REQ-APPROVAL-004 / TC-006 | PASS；CLI 原行为、预授权跳过审批、批准后仍拒绝路径越界/.git；既有 SDK 符号链接、硬链接、shell 取消等回归全通过 |
| REQ-APPROVAL-004 / TC-007 | PASS；两次进程启动、会话恢复、退出终端模式恢复；实际 `./han-agent` 启动且 PATH 不包含 Cargo。evidence/result.json |

新审批 PTY 最终 8 次本地 fixture 请求；完整原始 ANSI/cells/session/请求及真实 HTML 在 work/approval-acceptance/，精选文本在本目录 evidence/。原有 acceptance_tui.py 再验收 Key 保存与更新、模型切换历史、忙时拒绝、Markdown、滚动及退出，全部通过；专用 Keychain fixture 已清理。

修复与复验：首次脚本滚动距离不足（70 行小于 97 行），增加滚轮覆盖至末尾后通过；Clippy 指出的布尔式已简化。视觉复核发现半透明效果的背景边缘会露出 CJK 字符，改为清屏后的独立审批面板，最终 PTY 快照边缘整齐。

## 3. 未解决问题

本轮未测试真实供应商模型是否会改写请求以绕过用户拒绝，fixture 只证明宿主权限边界和工具副作用。Shell 审批授予当前用户命令能力，没有 OS 沙箱；UI 在审批前明确说明。未实现 MyGo 窗口，仅提供可复用审批协议。
