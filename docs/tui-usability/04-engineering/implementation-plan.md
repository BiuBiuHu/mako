# TUI 使用体验实施计划

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 初始计划与验收 | 用户要求修复完整 TUI 使用闭环 | CLI、TUI、Runtime |

## 1. 当前决策

模式 implementation-loop。授权：用户要求“所有问题按顺序依次执行”，明确要求 Key 保存、模型切换、滚动、Markdown、HTML 工作区实测与无需 Cargo 的启动方式；此前已授权本仓库 GitHub 发布。此轮无公开网站/生产服务部署、无付费模型调用授权扩展。

## 2. 项目发现

项目根 `/Users/ysh/code/ai/codingAgent`，单 Git 仓库、Cargo workspace；入口 apps/han-agent，SDK/Runtime/TUI 分层。基线 25bcb2e，环境变量见 examples/han-agent.example.toml。开发 `cargo run -- tui`；测试按包 `cargo test -p ...`；检查 `cargo fmt --all --check`、`cargo clippy --workspace --all-targets -- -D warnings`。无常驻 API 端口，验收 HTTP fixture 只监听随机 loopback 端口。

## 3. 保存点

已保存当前三个 Runtime 文件改动到 `work/checkpoints/tui-usability-before-opc.patch`；基线 HEAD 在同目录 commit 文件。main 已 `pull --ff-only` 同步 origin/main；新分支 feat/tui-usability。保留用户/前序成果，不 reset。回滚采用 revert 本 feature 提交，原 Key 条目可独立删除；不删除工作区文件。

## 4. 变更清单与影响

| 模块 | 改动 | 验证 |
|---|---|---|
| launcher、scripts/build.sh | 一次构建到 dist，启动不执行 Cargo | PATH 隔离 Cargo 后实际启动 |
| CLI credential store | OS keyring 按 provider+endpoint 保存，环境变量覆盖；失败明确提示 | fake store 契约、macOS 存取后冷启动 |
| Runtime/Agent | 空闲切模型，保留通用消息、移除专用推理字段；快照增加模型身份 | 并发拒绝、会话原子写入、模型收到迁移历史 |
| TUI | F2 模型选择、Key 面板、鼠标/键盘滚动、Markdown、固定输入区 | 单元+TestBackend+真实 PTY 状态验收 |
| docs/tests | 可执行 HTML 场景与证据 | HTML 文件与请求日志、屏幕状态、退出恢复 |

影响单仓库。没有 DB、云缓存、队列、对象存储、移动端或网站迁移。JSONL 快照新增 provider/model、事件新增 model_changed 为可加性变更，旧前端必须容忍未知事件。凭证不进入模型消息、session、git 文件或命令行参数。SDK 不依赖 UI 或凭证库，系统凭证 owner 为 CLI 宿主，Runtime 只接收已创建 provider。

## 5. 执行顺序

1. REQ-TUI-001 启动：提供 launcher/build 脚本，退出条件为无 Cargo 可进入界面。
2. REQ-TUI-002 凭证：native keyring 持久化、重启读取、更新/错误态，拒绝明文文件兜底。
3. REQ-TUI-003 模型：厂商预设+自定义 model ID，F2 空闲切换、忙时拒绝；保存/恢复一致。
4. REQ-TUI-004 滚动与 REQ-TUI-005 Markdown：鼠标滚轮、PgUp/PgDn、End 跟随；格式化标题/列表/行内代码/代码块。
5. REQ-TUI-006 工作区：真实 PTY+HTTP 模拟服务驱动文件工具创建 HTML，验证文件内容及终端滚动/切模型/凭证冷启动，不把 fixture 当真实模型质量证据。

每项最小验证失败即定位修复后继续，不累积未知失败。

## 6. 开源调研与自动执行循环

保留 Ratatui 0.29/Crossterm 0.28（现有框架）；Markdown 采用 tui-markdown 0.3.0（Ratatui 0.29、Rust 1.80 兼容），adapter 调整库的源样式围栏；0.2.0 依赖旧 Ratatui 0.26 不采纳，最新主线依赖升级成本较高。本轮不升级整个终端框架。Markdown 优先复用兼容版本，pulldown-cmark 是不兼容时的 parser 备选，不自写 Markdown 语法。系统密钥采用 keyring 3.6 native backend：macOS Keychain、Windows Credential Manager、Linux Secret Service；拒绝明文 TOML 与 security CLI 的 key 参数方式。库见 https://docs.rs/tui-markdown/ 、https://docs.rs/keyring/3.6.3/keyring/ 、https://docs.rs/ratatui/0.29.0/ratatui/ 。依赖升级与包体成本检查后锁定 Cargo.lock；目标 Rust 1.85，实测编译器1.92。

证据统一记录 evidence-manifest.md。触发 Runtime 公共契约/凭证/CLI 跨层变更，因此最终扩展 workspace 回归；SDK 文件工具变化不纳入功能开发，但 HTML 端到端通过其真实执行路径。

## 7. 兼容、迁移与回滚

保持 run/chat/serve 与环境变量工作方式。Key 按 endpoint 隔离，失败不覆盖已有值。切模型保持聊天与工具结果，清掉 opaque provider 扩展；恢复会话须指定最后使用的 provider/model。OS 凭证库不可用时不能虚报“已保存”，提示原因并允许显式仅本次运行。

## 8. 风险与未解决问题

真实厂商 API 与质量验证需要有效凭证，此轮先本地 fixture 防止费用和测试密钥误用。Linux Secret Service 必须在桌面会话中可用；无桌面 CI 使用 fake store 测试，不能代替平台实测。GUI 桌面窗口不在本轮。

## 9. 当前实施结论

上述五阶段全部完成本地功能验证。最终 workspace 回归、原生 Keychain、真实 Release launcher/PTY 与 HTML 场景通过；证据见 evidence-manifest.md。Code Review 见 code-review.md。原 skill 中独立 test-report/integration-report 模板未安装，使用 document-standard 的主文档结构记录，不影响已授权实施。

CI 影响补充：排查旧 run 的 macOS ARM runner 容量取消，workflow 固定标准 macos-15-intel，与本机 ARM 形成互补；Ubuntu 继续保留。此为既有 CI 恢复，不发布云服务。
