# 目标模式：测试报告

日期：2026-12-13 · 环境：Linux x86_64，`cargo build --release`，本地模拟 OpenAI 兼容服务（非流式，不调用真实模型）

## 结果

| 项目 | 命令 | 结果 |
|---|---|---|
| 格式 / Lint | `cargo fmt --all --check`；`cargo clippy --workspace --locked --all-targets -- -D warnings` | 通过 |
| 全部单元与集成测试 | `cargo test --workspace` | 通过（新增 `crates/mako-runtime/tests/goal.rs` 8 项、命令解析与 token 统计 2 项、空工具请求 1 项） |
| 目标模式 PTY + 无界面验收 | `work/qa-venv/bin/python scripts/acceptance_goal.py --binary target/release/mako` | PASS，23 项检查，30 次模拟请求 |
| 回归 PTY 验收 | `acceptance_planning / steering / approvals / context` | 全部 PASS |

## 验收覆盖

1. `/goal 目标` 立即开始，自动连续 4 轮（每轮写一个文件），第 4 轮模型调用 `update_goal(complete)` 附证据，TUI 显示“目标已完成”和证据，会话文件里状态为 `complete`。
2. 某轮没有任何工具调用（模型在提问）→ 自动暂停，状态栏显示“目标已暂停”；`/goal` 弹出状态且不调用模型；`/goal resume` 继续并完成。
3. `/goal --turns 2`：两轮后发起一次**不带 tools / tool_choice** 的收尾请求，模型总结后状态为 `budget_limited`。
4. 运行中 `/goal pause`：当前轮完成后暂停，下一轮不会开始。
5. 运行中 Esc：立即中断，目标保存为 `paused`（说明“已中断”）。
6. 退出后 `--resume`：目标恢复为暂停状态，不会自己跑；历史里的续跑消息显示为“目标模式（自动）”；`/goal clear` 后会话文件不再含 `goal`。
7. `mako run --goal --json` 完成时退出码 0、JSON 带 `goal`；`--goal-turns 1` 未完成时退出码 1 并提示“目标未完成”。

## 终端截图（文本）

完成场景：

```
┌ 对话 · 最新 · 焦点 ────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│WROTE_ONE_FILE GOAL_FILES                                                                                                       │
│                                                                                                                                │
│目标模式 · 自动继续第 3/20 轮                                                                                                   │
│                                                                                                                                │
│▸ ✓ write_file · a3.txt                                                                                                         │
│                                                                                                                                │
│Mako                                                                                                                            │
│                                                                                                                                │
│WROTE_ONE_FILE GOAL_FILES                                                                                                       │
│                                                                                                                                │
│目标模式 · 自动继续第 4/20 轮                                                                                                   │
│                                                                                                                                │
│▸ ✓ update_goal                                                                                                                 │
│                                                                                                                                │
│Mako · 8 轮                                                                                                                     │
│                                                                                                                                │
│GOAL_FILES_DONE                                                                                                                 │
│                                                                                                                                │
│目标已完成（4 轮 · 0 token · 0 秒）                                                                                             │
│                                                                                                                                │
```

轮数预算收尾：

```
┌ 对话 · 最新 · 焦点 ────────────────────────────────────────────────────────────────────────────────────────────────────────────┐
│你                                                                                                                              │
│                                                                                                                                │
│/goal GOAL_BUDGET 写 c1..c9                                                                                                     │
│                                                                                                                                │
│▸ ✓ write_file · c1.txt                                                                                                         │
│                                                                                                                                │
│Mako                                                                                                                            │
│                                                                                                                                │
│WROTE_ONE_FILE GOAL_BUDGET                                                                                                      │
│                                                                                                                                │
│目标模式 · 自动继续第 2/2 轮                                                                                                    │
│                                                                                                                                │
│▸ ✓ write_file · c2.txt                                                                                                         │
│                                                                                                                                │
│Mako · 5 轮                                                                                                                     │
│                                                                                                                                │
│BUDGET_SUMMARY 已写 c1、c2，剩余 c3..c9                                                                                         │
│                                                                                                                                │
│目标预算用尽（2 轮 · 0 token · 0 秒）                                                                                           │
│                                                                                                                                │
```

## 未覆盖

- 真实厂商模型（如 Qwen4-Max）下的实际表现：云端会话没有 API Key，需要在本机用真实模型试一个小目标，例如 `/goal --turns 5 让 cargo test 全部通过`。
- 流式输出下的中间轮显示：流式路径复用现有 `ModelTextDelta`，非流式路径由新事件 `goal_turn_finished` 补显示，本次验收覆盖的是后者。
