# TUI Evidence Manifest

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 本轮执行与验证记录 | 完成用户报告的 TUI 使用问题 | 本地 Rust 多包项目 |

## 1. 证据摘要

当前决策：实现与本地功能验证通过；GitHub Code PR 将承载本轮源码与此证据。无服务部署、无 Production 切流、无需 Release PR。测试模型是 loopback fixture，不代表真实模型质量。

- REQ-TUI-001～006 均完成本地验证。
- 自动测试：43 项通过，另 1 个原生 Keychain 测试默认 ignored、已显式执行通过；真实 PTY 验收通过。
- 当前本机可执行文件：`dist/han-agent`，SHA-256 `1ba0ec9596bbac638f1ff4d252f839c1900a2644993c054e3ca377f778aaab23`。启动入口 `./han-agent`。
- 当前测试工作区：`work/tui-acceptance/workspace/index.html`。
- 未执行：真实 Qwen/其他厂商付费调用、Linux/Windows 桌面凭证实机测试、MyGo GUI；无相关真实凭证/平台/GUI 实现，不虚报通过。

## 2. 命令证据

| 日期 | 命令 | 目录 | 结果 | 输出 |
|---|---|---|---|---|
| 2026-12-09 | `git pull --ff-only` / `git switch -c feat/tui-usability` | 项目根 | 同步成功；原 Runtime 修改已用 patch 保存 | 基线25bcb2e，保存点在 work/checkpoints |
| 2026-12-09 | `cargo test -p han-agent-tui -p han-agent-runtime --locked` | 项目根 | 直接测试通过；Markdown 围栏样式问题修复后复验通过 | 测试报告 |
| 2026-12-09 | `cargo test --workspace --locked` | 项目根 | 43 passed / 1 native ignored | 本地 work/final-tests.log |
| 2026-12-09 | `cargo test -p han-agent --locked secrets::tests -- --include-ignored` | 项目根 | 原生 Keychain 存/取/删通过 | 独立 fixture 条目已删除 |
| 2026-12-09 | `cargo clippy --workspace --locked --all-targets -- -D warnings` / fmt | 项目根 | 通过 | 无警告 |
| 2026-12-09 | `cargo check -p han-agent --no-default-features --locked` | 项目根 | 通过 | 无 TUI 依赖；保存方法按 feature 编译 |
| 2026-12-09 | `./scripts/build.sh` | 项目根 | Release 构建并复制可执行文件成功 | 本机 dist/han-agent |
| 2026-12-09 | `PATH=/usr/bin:/bin ./han-agent --version` | 项目根 | 无 Cargo PATH 成功启动 | han-agent 0.2.0 |
| 2026-12-09 | `work/qa-venv/bin/python scripts/acceptance_tui.py --binary ./han-agent` | 项目根 | 完整 PTY 验收通过 | ../05-testing/evidence/summary.json |

## 3. 页面和客户端证据

| 需求 | 真实状态 | 结果 | 快照 |
|---|---|---|---|
| REQ-TUI-002 | 遮罩输入 Key；Enter 保存 | 屏幕/会话没有 Key 原文 | ../05-testing/evidence/01-key-masked.txt |
| REQ-TUI-005 | 长 Markdown 的代码块/标题/粗体 | 无源围栏，实际屏幕单元有 bold/color 属性 | ../05-testing/evidence/02-markdown-bottom.txt、markdown-styled-cells.json |
| REQ-TUI-004 | 鼠标滚动、PageUp、End | 可回看旧行；输入区固定；回到最新 | ../05-testing/evidence/03-mouse-scroll.txt、04-keyboard-scroll.txt |
| REQ-TUI-004 | 工具区独立滚动 | 不移动对话区，按终端坐标比较 | ../05-testing/evidence/05-tools-scroll.txt |
| REQ-TUI-003 | `/model` 面板、切换后继续任务 | 正确模型/凭证，历史保留、旧密文清除 | ../05-testing/evidence/06-model-picker.txt、07-switched-context.txt |
| REQ-TUI-003 | 执行中按 F2 | 拒绝切换，Esc 可取消 | ../05-testing/evidence/08-busy-switch-rejected.txt |
| REQ-TUI-002 | `/key` 更新、退出、冷启动 --resume | 不再要求 Key，服务端接受新凭证；凭证 fixture 已清理 | ../05-testing/evidence/09-cold-start-restored.txt |

## 4. API 和数据证据

本地模型 fixture 共接收 6 次请求；Authorization 只做布尔断言，不写入版本库。真实 Runtime 执行 write_file、10 次 read_file 和 run_command，工作区 HTML 为 781 字节，HTMLParser/标题断言输出 HTML_VALID。切换后的模型收到原对话和工具结果，未收到旧 reasoning_content/encrypted_content。会话记录最后模型身份为 fixture-model-b，无测试 Key。原始脱敏请求在 work/tui-acceptance/requests.redacted.json（不入 Git）。

## 4.1 运行时和环境证据

终端为 macOS PTY，130×32，TERM=xterm-256color，fixture 子进程 PATH 排除 Cargo。构建工具链 Rust 1.92.0；依赖声明兼容 Rust 1.85。模型服务只监听随机 loopback 端口，代码工作区与用户项目隔离；测试结束关闭服务并删除两个专用 Keychain 条目。无 DB、云域名、alias 或服务间网络。

## 5. 失败和复验

| 失败 | 归因 | 修复/处理 | 复验 |
|---|---|---|---|
| 代码围栏仍显示原始标记 | 兼容 Markdown 库默认源样式 | adapter 改代码块外框，保留 parser 与 span style | 单元+真实终端通过 |
| Clippy 赋值与锁跨 await | 宏内格式/测试 guard 生命周期 | 显式赋值空格；复制测试消息后释放 guard | Clippy 通过 |
| 终端仿真器 display helper 对空 continuation cell 报错 | pyte 宽字符辅助函数 | 使用已解析的 cell data 生成快照，不自写 ANSI 解析 | 真实操作通过 |
| 测试环境 NO_COLOR 禁用样式 | 宿主环境 | fixture 显式使用 xterm-256color 并移除 NO_COLOR | 实际 bold/color 断言通过 |
| 工具区滚动对话断言误报 | 按 Python 字符截取与终端列坐标不一致 | 按屏幕 cell 坐标比较 | 通过 |
| 无 TUI build save 未使用警告 | host feature 边界 | 保存方法只在 tui/test 编译 | headless check 通过 |

## 6. 未执行验证

真实厂商鉴权/输出质量未跑（未获取用户真实凭证，避免费用与误用）；本地 fixture 是接口与交互证据。Linux/Windows 原生桌面凭证不可在当前 macOS 实机核销；CI 只承担构建和非 native 测试。没有专用 test-report/integration-report 模板文件，报告沿用 skill document-standard 的版本/决策/结果/风险结构，未因此暂停已授权实施。

## 7. GitHub CI 基线排查

旧基线 25bcb2e 的 Actions run 48103789989：Ubuntu 检查全部 success；macOS 作业无步骤运行即取消，annotation 为 “The job was not acquired by Runner of type hosted even after multiple attempts”，同时提示 ARM runner 容量。它不是代码测试失败。当前 workflow 改用标准 `macos-15-intel`，本机仍提供 ARM 实测；标签依据 https://docs.github.com/en/actions/reference/runners/github-hosted-runners ，未采用 larger runner。当前 Code PR 的远端结果另行回填，未拿旧结论替代本轮验证。

Code PR #1：https://github.com/BiuBiuHu/codingAgent/pull/1 。为避免 feature push 与 PR 同候选重复执行，CI 仅保留 main push 和 pull_request 触发；本轮 superseded 的重复运行取消，保留最新 PR 候选验证，不取消其它任务。
