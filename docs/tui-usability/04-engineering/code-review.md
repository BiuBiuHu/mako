# TUI 本地 Code Review

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 本轮执行与验证记录 | 完成用户报告的 TUI 使用问题 | 本地 Rust 多包项目 |

## 1. 当前决策

本地自审通过，进入 Code PR。已有用户实现与 GitHub 同步授权，不涉及共享生产环境部署。

## 2. 审查范围与结论

- 依赖方向：TUI→Runtime→SDK 保持；TUI 通过宿主 callback 请求设置，CLI 负责 native store/provider，未把 OS keychain 放进 SDK/Runtime。
- Key：按 provider+endpoint 隔离；env 优先，手动更新覆盖本次；失败不写项目或 session，不打印 keyring 原始错误（可能携带 bytes）；超长粘贴拒绝，不静默截取。
- 切换：Agent 新 session 候选持久化成功后才替换 provider；失败不变更当前模型，已注入 I/O 故障测试。Runtime 排除活动任务，缓存/会话保留通用消息、清理所有旧 opaque 扩展，含同模型 Key 轮换。
- UI：成熟 Markdown parser，样式随 CJK 换行保留；按宽度/内容缓存；滚动有上界，历史锚点不被新答案拉走。设置页与主页面清屏和恢复 mouse/raw/alternate-screen。单事件读取入口，无多 EventStream 残留线程。
- 启动：wrapper 不调用 Cargo；build 脚本单独构建并原子替换 dist 程序，不把本机产物提交 Git。
- 权限：保留 --allow-write/--allow-shell 语义，设置面板不能通过聊天提高权限。shell 仍不是 OS 沙箱。
- 兼容：run/chat/serve 参数不移除，增加系统凭证读取；快照新增 provider/model、事件新增 model_changed，旧客户端应忽略未知字段/事件。JSONL 不接收明文 Key 的新命令。
- 发布边界：单仓库 Code PR，未创建 Release PR、未部署网站/服务。测试 keychain 条目、端口已清理；work/dist 忽略，不含真实 Key。

## 3. 残余风险与下一步

系统凭证库被锁/无桌面服务时需要用户解锁或显式仅本次使用；当前 macOS 实测通过，Linux/Windows native 实机验收待对应平台。Markdown 不含完整 GFM 表格/图片或语法 token 着色；真实模型 token 流与 MyGo GUI 不在本轮。最终交付前核对 Code PR、远端默认分支与本地归位（如执行合并）。
