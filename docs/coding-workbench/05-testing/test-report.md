# Coding Workbench 测试与联调报告

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-10 | 0.3 功能、边界与 PTY 验证 | 完整编码体验与项目定制 | 四个 Rust 包 + JSONL |

## 1. 当前决策

本机功能验收通过：67 项自动测试通过，1 项原生 Keychain 单测保持显式 ignored；原生 Keychain 另由现有完整 TUI PTY 实测保存、更新与冷启动。fmt、Clippy -D warnings、headless/runtime 独立检查、release 构建通过。最终远端双平台检查以关联 Code PR 的精确候选 Actions 为准。

## 2. 需求到证据

| 需求 | 实际验证 | 证据 |
|---|---|---|
| REQ-WB-001 | 真实命令退出 7，UI 显示失败；stdout/stderr/退出码可见，read_file 文本可读；详情滚动 | TUI tool_output 单测、PTY 03-command-details.txt |
| REQ-WB-002 | 恢复初始会话显示标记；导出含原始工具结果；/new 不覆盖旧文件；新进程恢复工作区偏好/会话 | Runtime extensions tests、PTY result.json / 01 / 10 |
| REQ-WB-003 | Unicode 多行 Up/编辑、历史召回、Ctrl+U；超限粘贴不截断或覆盖草稿；成熟编辑器提供撤销/重做 | Editor 单测、PTY 主流程 |
| REQ-WB-004 | 真实分段 SSE 显示 BEGIN→END；HTTP 每 3 字节切块仍正确合并中文/工具 JSON；推理/密文不进可见 delta；缺 DONE 不写文件 | protocol.rs streaming 两项、SDK streaming 单测、PTY 04-streaming |
| REQ-WB-005 | F4 可选日志、焦点、独立滚动与窄屏单列；Markdown/CJK 样式；80×24、普通与极小终端不 panic | TestBackend、原 TUI PTY、09-narrow-layout.txt |
| REQ-WB-006 | 审批包含 edit diff、全部参数、actor；子代理未批准无文件，允许后精确创建；拒绝/取消无待审批副作用；权限撤销 | Runtime approvals/extensions、approval PTY、06-subagent-approval.txt |
| REQ-WB-007 | 模型偏好落盘、下一进程恢复；Key 与权限不落入偏好；凭证来源/endpoint 可见；原生存储回归 | CLI preferences 单测、PTY 08-status / 10-model-preference-restored |
| REQ-WB-008 | 根/嵌套指令、别名与作用域传入 system；拒绝 symlink/外部配置；元数据变更必须 reload | SDK project tests + Runtime 请求捕获 |
| REQ-WB-009 | 元数据目录不含技能正文；显式 $skill 与模型 activate_skill 后获得正文；无效 YAML 不全局加载；同名优先覆盖有诊断 | SDK project / Runtime extensions tests、PTY /skills |
| REQ-WB-010 | 子代理独立两消息初始上下文、只读工具列表，伪造 write_file 被拒绝；写子代理复用审批，取消父任务解除等待；不支持的 disallowedTools 模式在模型调用前拒绝 | Runtime extensions 5 tests、PTY reviewer/writer 文件断言 |
| REQ-WB-011 | 本地命令不增加 HTTP 请求、未知命令被拒绝；/project /reload 更新上下文；旧 CLI/JSONL submit/cancel/shutdown 继续通过 | PTY 请求计数、protocol.rs 原有契约 tests |

实际终端测试为 macOS、130×32 和 80×24，所有模型来自 loopback fixture，无真实 API 费用。新增 workbench 场景共 9 次 fixture 请求，保留真实 Rust/HTTP/文件/命令/子代理/PTY；输入 PATH 排除 Cargo。权限场景另 8 次请求。根入口 ./han-agent 直接启动 0.3 二进制。

## 3. 失败、归因与复验

- 首次移除常驻侧栏使旧渲染断言读不到 ToolStarted；将操作加入主时间线后复验。
- 新会话测试发现 reload 后保存动作重写旧 system；新会话保留已有旧文件原字节，仅为新会话写新路径后通过。
- HTTP fixture 把子代理完成一次工具调用后的消息数误写为 3（实际 system/user/assistant/tool 共 4）；修正 fixture 后整个流通过，无产品绕过。
- Rust async-trait 对流式回调生命周期需要显式高阶约束，已修复；Clippy 类型复杂度、跨 await guard 和宏内赋值格式均修复后通过。

## 4. 影响范围与未执行

本轮跨 SDK/Runtime/CLI/TUI 公共契约，执行 workspace 回归并把 workbench/approval PTY 加入 Linux + macOS CI。没有实际 MyGo 窗口、收费模型质量测试、所有终端模拟器、Windows 原生终端或 OS 沙箱验证；不以 fixture 冒充真实供应商能力。主题会话内生效，完整 GFM/图片/语法着色仍受现有 renderer 能力限制。

## 5. 未解决问题

无已确认且未处理的本轮 P0/P1；系统钥匙串访问提示仍由 OS 管理，UI 已补解释。源码/产物/PR/CI/默认分支与用户文件核销见 evidence-manifest.md 及 work/coding-workbench-delivery.json。
