# 0.2.0 多包架构验收记录

日期：2026-12-08（Asia/Shanghai）。工具链：rustc/cargo 1.92.0；执行平台：macOS。

| 检查 | 结果 |
| --- | --- |
| `cargo fmt --all --check` | 通过 |
| `cargo clippy --workspace --locked --all-targets -- -D warnings` | 通过，无警告 |
| `cargo test --workspace --locked` | 33 项测试通过（CLI/协议 14、Runtime 6、SDK 工具 10、TUI 3） |
| `cargo build --workspace --release --locked` | 通过 |
| `cargo check -p han-agent --no-default-features --locked` | 通过，无界面 CLI 不引入 TUI/Ratatui/Crossterm |
| Runtime 依赖树检查 | 不引入 Clap/Ratatui/Crossterm/TUI |
| 实际 PTY 终端检查 | TUI 正常绘制，Ctrl+Q 退出，终端属性恢复 |
| 加载生成的示例配置，运行 `providers` | 通过，输出五家厂商预设 |
| 离线演示（真实 Rust CLI → 本地 HTTP 服务 → 文件读取/编辑 → shell 断言） | 通过，4 轮模型调用，断言退出码 0 |

新增验证：多包独立依赖边界；JSONL ready、submit、错误请求、事件、snapshot、shutdown；通过 JSONL 取消真实 shell 并清理子进程；取消后工具配对完整、会话可恢复；重复提交拒绝、过期 run_id 取消拒绝；多订阅者事件顺序；最后一个客户端释放后取消；自定义执行器 panic 后关闭 Runtime；TUI Unicode 输入、小终端绘制与快照恢复后忽略旧事件。

保留全部原有模型与工具验证：Qwen 密文和推理扩展字段回传、多工具结果配对、真实 CLI JSON 输出、所有厂商预设的公共协议、429 重试、401 脱敏、截断响应拒绝、重复工具 ID、会话恢复及权限刷新、上下文字节预算、文件读写、唯一替换、路径越界、链接写入拒绝、忽略规则、输出截断、Unix 超时与取消时的进程组清理。

所有模型响应来自本机模拟服务；未使用真实厂商 API Key，尚未验证在线模型质量、账户权限、配额或实际费用。Linux CI 已配置但本次未在远程执行。Rust 1.85 是声明的最低版本，锁定依赖没有声明高于 1.85 的最低版本；本次实际编译验证使用 1.92.0。

GUI 方向为 Go + MyGo，本次交付跨语言 JSONL 接口与接入文档，尚未实现 MyGo 桌面窗口或安装包。模型继续通过 OpenAI 兼容 Chat Completions 接口工作，支持非流式文本任务；不含 MCP、自动上下文压缩或 OS 沙箱。完整运行方法与限制见 README。

## 2026-12-09：TUI Key 设置

新增无环境变量时自动进入 Key 设置页，`--configure-key` 覆盖本次启动的环境变量凭证。Key 支持遮罩输入、粘贴、清空和格式校验，只供本次进程使用；未实现持久化和启动时线上鉴权。

35 项自动化测试与 Clippy 通过。另用真实 PTY 和本机模拟 HTTP 服务验证：无 Key 环境变量启动 → 设置页输入 Key → 进入聊天 → 模型请求携带正确 Authorization → Key 未出现在终端输出和会话文件 → Ctrl+Q 退出并恢复终端。真实厂商鉴权仍需用户提供有效凭证验证。

## 2026-12-09：tui-usability 完整修复

当前 Key 设置已升级为系统凭证库保存与更新（取代上节“仅本次”的默认行为），支持显式 Ctrl+R 临时使用。新增无需 Cargo 的 ./han-agent 启动、F2 /model 模型切换、F3 /key、Markdown 样式、鼠标/键盘/独立工具滚动及历史锚点。43 项自动测试通过，原生 macOS Keychain 测试与真实 Release/PTY/HTML 工作区场景通过。完整范围、平台限制、失败复验及快照见 docs/tui-usability/04-engineering/evidence-manifest.md。

## 2026-12-10：0.3 Coding Workbench

新增可见工具输出/命令失败、默认会话恢复、多行编辑、增量模型文本、项目级指令/skills/rules/subagents、本地命令和模型偏好。67 项自动测试通过（另 1 项原生单测显式 ignored），Clippy、fmt、headless/runtime、release 通过；真实工作台 PTY 使用 9 次本地 fixture 请求验证创建文件/失败命令/技能/子代理审批/流式/恢复/导出，原审批与 Keychain/TUI PTY 回归通过。详见 docs/coding-workbench/05-testing/test-report.md 与 evidence-manifest.md；线上模型质量和完整竞品配置兼容不在此记录的通过范围。
