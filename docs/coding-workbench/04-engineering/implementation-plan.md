# Coding Workbench 实施计划

## 0. 版本历史

| 版本 | 日期 | 变更内容 | 变更原因 | 影响 |
|---|---|---|---|---|
| v0.1 | 2026-12-10 | 审查转为完整优化实施，加入项目扩展 | 用户要求以上问题与新增问题按顺序全部执行 | 四个 Rust 包、协议、文档 |

## 1. 当前决策

模式 implementation-loop。授权来源：用户“需要你优化，按照 opc-skills 优化”“以上的问题，以及刚提到的问题，都处理按顺序执行”。suagent 解释为产品 subagent 功能；不据此启动本次开发的协作 agent。此前审查合并到本 feature coding-workbench。

按实际编码闭环优化，复用 SDK/Runtime/TUI 分层。新增项目发现与上下文索引、技能按需读取、受控子代理；UI 用时间线呈现工具结果和操作，保持后续 GUI 可以复用 Runtime 的事实数据。

## 2. 项目发现

单仓库 Cargo workspace，Ratatui 0.29 / Crossterm 0.28。./han-agent 执行 dist/han-agent；scripts/build.sh 构建。检查 cargo fmt、clippy、workspace tests；PTY fixture 在 scripts/acceptance_*.py。模型请求默认非流式，API Key 由宿主 keyring 管理。无云部署或数据迁移。
初始 main ec93c50478341ad0f4edbf37ca1e0bb4a7e67c82，仅用户未跟踪文件 qwen-intro.html。原样保留，不加入本次提交。

## 3. 保存点

work/checkpoints/coding-workbench/{tracked.patch,status.txt,commit.txt,qwen-intro.html}。main pull --ff-only 成功后创建 feat/coding-workbench。回滚为恢复该基线源码并重建，不删除用户文件。

## 4. 变更清单

| 模块 | 改动 | 原因 | 验证 |
|---|---|---|---|
| TUI | 工具结果、命令状态、历史、编辑、布局、详情、命令入口、审批 diff、错误动作 | 已确认 UI 缺口 | 单测 + 真 PTY |
| Runtime | 可恢复历史、活动状态、项目上下文、按需技能和受控子代理、权限撤销 | 提供真实事实，供 UI/GUI 复用 | 会话/权限/项目集成 |
| SDK | 项目文件发现、解析、安全路径、glob、可选流式扩展 | 国产模型适配继续共享协议 | HTTP fixture / 文件隔离 |
| CLI 宿主 | 项目配置、偏好与凭证来源、命令接入 | 设置可解释且可恢复 | 启动/保存/恢复 |

## 5. 执行顺序

1. 工具结果状态、会话恢复、编辑器与输入限制；复现先前审查的退出码 7 仍显示完成、历史在模型可见而 UI 不可见、多行 ↑ 不移动。
2. 任务时间线、活动状态、布局/焦点、审批 diff、设置与本地命令。
3. 项目 skills/rules/subagents/AGENTS.md；权限继承、错误诊断、可见来源与重新加载。
4. 综合验证、修复与复验；更新本地二进制、GitHub PR/CI、归并 main 并核销工作区。
每阶段退出条件为行为验收通过；失败先读日志定位，再最小修复，不叠加未解释故障。

## 6. 自动执行循环与开源调研

调研日期 2026-12-10，官方文档：Codex AGENTS.md（https://developers.openai.com/codex/guides/agents-md）、skills（https://developers.openai.com/codex/skills）；Claude Code memory、skills、sub-agents（https://code.claude.com/docs/en/）。借鉴项目指令来源可见、SKILL.md 按需加载、独立上下文与受限工具；本实现明示支持的子集，不承诺运行他方 hooks/plugin/MCP 配置。
编辑器候选 tui-textarea 0.7.0：维护者文档 https://docs.rs/tui-textarea/0.7.0/tui_textarea/，兼容现有 Ratatui，复用多行编辑/撤销/光标，避免继续手写编辑器。diff 使用 similar 2.7（https://docs.rs/similar/2.7.0/similar/），不引入 GUI/native 依赖。YAML frontmatter 使用 serde_yaml_ng 0.10（https://docs.rs/serde_yaml_ng/），支持多行描述/数组而非手写 YAML。锁定依赖并实测 MSRV/编译兼容；维护风险通过小 adapter 隔离。现有 tui-markdown 保留；表格/长代码等增强以其能力与可读降级为准。
最小检查逐模块运行；公共协议/模型执行/取消路径改变后再跑完整 workspace 和两平台 CI。证据写 evidence-manifest.md；审查 code-review.md。

## 7. 兼容、迁移与回滚

旧 CLI flags/JSONL 命令保留。新字段 serde default；新扩展命令为加法。project 配置不授予写入/Shell，不自动运行脚本或 hooks；子代理共享上级审批但工具白名单只能收紧。新偏好不存 Key。保留原凭证和会话格式，刷新本次项目上下文。

## 8. 风险与未解决问题

子代理使用当前厂商/模型，独立上下文、有深度/轮次预算、取消链与审批；不暴露无限递归。真实厂商质量需真实调用，本轮低成本本机 fixture 为默认验证。项目根以 workspace 为信任边界，不能扫描主机目录或通过 symlink 导入外部配置。
