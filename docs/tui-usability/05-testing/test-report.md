# TUI 测试与联调报告

## 0. 版本历史

| 版本 | 日期 | 变更 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-09 | 本轮执行与验证记录 | 完成用户报告的 TUI 使用问题 | 本地 Rust 多包项目 |

## 1. 当前决策

REQ-TUI-001～006 的本地验收通过。不是云端模型质量或线上发布报告。以 evidence-manifest.md 为唯一证据索引，不复制原始凭证或完整二进制到 Git。

## 2. 结果与调用链

- 43 项 workspace 自动测试通过；默认忽略的 macOS native Keychain 用例已单独跑过；Clippy/fmt/无 TUI 构建通过。
- 真实 Release launcher→TUI→Runtime→SDK→loopback 模型 fixture→工作区 HTML/命令工具，完整执行成功。
- 首次输入→native Keychain 保存→/key 更新→退出→--resume 冷启动→新 Key 鉴权成功；会话与终端输出无 Key。
- /model 面板选择→Runtime 原子切换→新模型看到通用历史、不带旧推理字段；忙时 F2 拒绝、Esc 取消有效。
- 长 Markdown 的 mouse wheel、PgUp、End、工具区独立滚动和固定输入区在真实 PTY cell 快照中验证。
- 关键页面快照位于 evidence/；工作区在 work/tui-acceptance/workspace/index.html，测试已完成文件断言和 HTMLParser 验证，未把静态 fixture 当作模型的真实创作能力。

## 3. 风险与未执行

真实 Qwen/其他国产模型 API 尚未调用；缺少真实凭证与费用范围，不以本地 mock 代替线上质量。Linux/Windows native credential store 实机未验证；CI 可验证编译和非 native 行为。MyGo GUI、完整 GFM 表格/图片、模型 token 流、应用签名/安装包不在本轮。

## 4. 失败复验与清理

Markdown 围栏、Clippy、终端仿真宽字符/NO_COLOR、坐标断言问题均已归因并复验，详见 evidence manifest。测试只操作独立 HTML workspace 和专用 fixture Keychain 条目，所有端口/测试凭证都已清理；保留工作区与快照用于审阅。
