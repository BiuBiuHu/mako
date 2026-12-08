# TUI 验证策略

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 初始计划与验收 | 用户要求修复完整 TUI 使用闭环 | CLI、TUI、Runtime |

## 1. 当前决策

优先直接模块、受影响公共契约及真实交互。最终 workspace 回归由 Runtime 消息迁移、凭证持久化与启动链路跨模块变更触发，不以构建代替功能。

## 2. 需求到测试追踪

| 需求 | 验收/用例 | 证据 |
|---|---|---|
| REQ-TUI-001 | TC-001 无 Cargo 的 PATH 启动已构建二进制 | launcher 日志 |
| REQ-TUI-002 | TC-002 保存→退出→再次启动无需输入；更新；存储失败不虚报成功；屏幕与 session 无 Key | store 单测、原生 Keychain fixture、PTY |
| REQ-TUI-003 | TC-003 空闲切换；忙时拒绝；取消选择不改变；新模型得到通用历史、没有旧推理密文 | Runtime 单测+PTY 请求 |
| REQ-TUI-004 | TC-004 长历史鼠标向上/向下、PgUp/PgDn、End；阅读旧消息不被新消息拉走；工具区独立滚动 | TestBackend 可见文本+PTY |
| REQ-TUI-005 | TC-005 标题/粗体/列表/行内代码/代码块有样式且无原始标记，CJK 不错位 | styled spans/TestBackend |
| REQ-TUI-006 | TC-006 TUI 提交→tool write_file→实际 index.html→返回 Markdown→检查滚动→退出 | 工作区文件、接口 fixture 记录、终端快照 |

## 3. 范围

必测 TUI、CLI、Runtime、凭证存储；相邻回归 run/chat/serve、会话恢复、工具配对、权限与 shell 取消。无数据库、认证账号、网站部署或 MyGo 窗口；不请求收费图片/视频/真实模型生成。

## 4. 风险与边界

P0：Key 泄漏/丢失、错 endpoint 复用、切换丢失上下文或写坏会话、忙状态竞态；P1：滚动锁定/回到底部、Markdown 格式、窄终端布局与输入可见。所有测试使用临时目录/专用假 Keychain 条目，清理 fixture，不触碰用户已有凭证。

## 5. 命令和数据

`cargo test -p han-agent-tui`、`cargo test -p han-agent-runtime`、CLI 契约测试；最终 `cargo test --workspace --locked`、Clippy、fmt、release。真实终端使用 PTY，存取不回显凭证。HTML fixture 使用 loopback mock 模型服务，保留真实文件执行与断言。

## 6. 报告与联调

测试报告写明通过、失败复验、未执行和残余风险；每项需求映射证据，不使用“Ready/HTTP 200”代替副作用与冷启动验证。系统拓扑为 TUI→Runtime→SDK→本地 HTTP fixture/工作区/OS keyring。日志只保存脱敏信息。真实供应商请求尚未执行需明确标注。

## 7. 未解决问题

待实施记录实际结果；没有用户真实 API Key，不对模型质量作通过承诺。
