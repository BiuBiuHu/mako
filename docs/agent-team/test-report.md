# Agent Team 测试报告

日期：2026-12-13 · 环境：Linux x86_64，Rust 1.97，release 构建 · 模型：本地 fixture（不调用真实厂商）

## 结论

通过。`cargo test --workspace`、`cargo clippy --all-targets` 全部通过；新增 PTY 验收 `scripts/acceptance_team.py` 连续 4 次通过；与团队无关的 PTY 验收（approvals、workbench、planning、steering）回归通过。

## 自动化测试

| 层级 | 用例 | 验证点 |
|---|---|---|
| 单元（`agent/team.rs`） | `claims_respect_owner_and_dependencies` | 依赖未完成不能认领；队友不能抢别人的任务、不能替别人指派；lead 可以指派 |
| | `file_ownership_blocks_others_until_release` | `./src\Main.rs`、`src//main.rs`、`SRC/main.rs` 视为同一文件；释放后他人可写 |
| | `messages_validate_recipients_and_size` | 不能发给自己/不存在的成员；空消息和超过 16 KiB 被拒；没有 run 时不唤醒队友 |
| | `stop_returns_unfinished_tasks_to_the_pool` | 停止的队友的未完成任务回到待领取；之后不能再给它发消息 |
| | `names_are_restricted` | 队友名格式与保留名 |
| 集成（`tests/team.rs`，路由式 fake 模型） | `teammates_work_in_parallel_and_the_lead_waits_for_them` | 两个队友的模型调用时间重叠；写对方文件被拒绝；队友互发消息；lead 先给出中间回答后被自动挂起，收到全部汇报才结束；结束时所有队友空闲 |
| | `idle_teammates_claim_unblocked_tasks_in_order` | 空闲队友按顺序自动领取任务，依赖任务等前置完成；同一任务不会派两次 |
| | `cancelling_the_lead_stops_teammates_and_keeps_them_for_later` | 取消 lead 时 3 秒内结束（队友正在 30 秒的模型调用中）；队友保留对话，下一轮可以继续派活；中断通知在下一轮送达 lead |
| | `concurrent_teammate_approvals_are_queued_one_at_a_time` | 两个队友同时需要审批时只弹一个，回答后才弹下一个，`actor` 为队友名。**去掉排队门后该用例失败**（第二个请求覆盖第一个，导致一次写入被当作拒绝） |
| | `team_tools_are_hidden_until_team_mode_and_off_dissolves` | 未开启时没有团队工具和提示词；`/team` 开启、`/team status`、`/team off` 解散 |

## PTY 验收（真实二进制 + 终端模拟）

`work/qa-venv/bin/python scripts/acceptance_team.py --binary target/release/mako --old-binary <旧版>`

1. 旧版二进制输入 `/team`：`未知本地命令：/team`（证据 `evidence/00-old-binary-no-team.txt`）。
2. `/team`：本地切换，不调用模型，状态栏显示 `团队模式`。
3. lead 创建 frontend、backend 两名队友和两个指派好的任务。两名队友的第一次模型调用（各 1 秒）重叠 1.00 秒。
4. 两个写入审批依次弹出，标题为 `工具：write_file · 队友 frontend` / `队友 backend`，同一时刻只有一个弹窗。
5. frontend 尝试覆盖 backend 正在负责的 `back.txt`：直接拒绝，没有弹审批；`back.txt` 内容保持 `BACK_CONTENT`。
6. 队友空闲后自动领取指派给自己的任务并标记完成；界面显示 `团队任务 2/2`。
7. lead 第一次回答 `LEAD_WAITING` 后没有结束，等到 4 条汇报后才输出 `TEAM_ALL_DONE`（lead 共 6 次模型调用）。
8. `/team status` 弹窗列出成员和任务。

证据：`docs/agent-team/evidence/`（屏幕文本与 `result.json`）。

## 未覆盖 / 已知限制

- 未用真实模型（Qwen 等）跑过团队模式：模型是否会合理拆分任务、是否遵守文件归属提示，需要在有 API Key 的环境里实测。
- Windows 未实测；团队代码不涉及平台相关 API（纯 tokio 任务与内存状态）。
- `run_command` 不受文件归属保护（设计文档 4.6）。
