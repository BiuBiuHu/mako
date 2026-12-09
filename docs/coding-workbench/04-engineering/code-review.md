# Coding Workbench 代码评审

## 0. 版本历史

| 版本 | 日期 | 内容 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-10 | 实现自查、权限与兼容审查 | 用户要求完整优化 | SDK/Runtime/TUI/CLI |

## 1. 当前决策

主 Agent 自查，不声称独立 reviewer。按工具事实→会话/编辑→项目扩展→终端闭环顺序验证。版本 0.2→0.3，因新增完整项目定制与委派场景使用 MINOR；Session v1 和默认 CLI 权限行为保留。

## 2. 审查与修复

- SDK 保持无 UI/凭证库依赖；ProjectContext 只处理工作区数据，YAML 使用成熟解析器，不执行 hooks/scripts。路径按组件拒绝 symlink/越界，解析错误有诊断；正文和元数据指纹绑定，变更后要求 /reload，避免旧 paths 与新正文混用。
- 指令和 rules 带来源/作用域放入模型上下文，skills 目录与正文分开。规则是模型指令，不是机器 ACL；真实权限始终由 Runtime/SDK 控制。
- 子代理共享当前 provider 和审批控制器，但独立 Session、有工具白名单、默认只读；disallowedTools 优先，未知字段/命令模式失败而非静默放行；4 次/8 轮预算，无递归。审批显示 actor，取消不遗留等待状态。
- SSE 严格验证 DONE/finish_reason 后才提交工具消息和副作用；非正常结束保留错误，不执行半个工具。保留推理扩展但只向 UI 发可见文本。普通 JSON 返回可兼容；unsupported provider 可配置 streaming=false。
- 进度/UI 输出和持久历史排除 system/provider extra。命令非零/超时/null exit 不标成功；工具输出遵守 SDK 上限并显示截断，长结果可查，原始会话保留事实。
- 多行编辑采用 tui-textarea；diff 采用 similar，100ms 计算 deadline，原参数仍可完整审阅。单列与可选侧栏适配窄屏；焦点和输入超限明确。
- 本地命令不会发给模型；导出通过 Runtime + SDK 工作区路径校验、拒绝覆盖已有文件。新会话不覆盖旧会话文件。自动会话索引只允许工作区安全相对路径，模型偏好不持久化凭证/权限；CLI 显式参数优先。
- 原有 Keychain/native API、模型历史迁移、工具配对、Unix shell 清理、JSONL 继续回归。用户 qwen-intro.html 未纳入变更。

高频流式文本按 33ms 限制重绘；滞后同步时清理缓存和未完成片段。每条消息独立 Markdown 渲染，防止工具预览截断代码块后影响下一条消息；增加专门回归。

## 3. 未解决问题

无已确认且未处理的 P0/P1。真实供应商模型的指令遵循与各自 SSE 扩展需要真实账户验证；Shell 无 OS 沙箱。此轮不实现 GUI 窗口、跨模型子代理、完整 GFM/语言高亮、后台递归代理或第三方 hooks。
