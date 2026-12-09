# Coding Workbench 验证策略

## 0. 版本历史

| 版本 | 日期 | 内容 | 原因 | 影响 |
|---|---|---|---|---|
| v1 | 2026-12-10 | 分层单测、HTTP 与 PTY 验证 | UI 和项目执行链路均变更 | 四包 + stdio |

## 1. 当前决策

先对审查中的已确认问题做模块复验，再验证配置解析与项目边界、子代理执行与取消。因改变公共契约与模型循环，最后升级 workspace 回归、两平台 CI。核心源码与 UI 解耦，不能以 cargo build 代替交互验收。

## 2. 范围和用例

- SDK：项目配置优先级、来源/作用域、YAML 错误、symlink、文件修改后 reload；HTTP SSE 分块、正常/异常终止与思考字段保留。
- Runtime：技能显式和工具激活；子代理隔离、默认/自定义工具白名单、审批与取消、未知限制失败；新会话/历史导出、权限撤销、模型切换及已有工具配对。
- TUI：真实退出状态、文件文本与截断；Unicode 编辑、历史与超限；普通/窄屏/极小布局；审批参数/diff/default-deny/actor；本地命令、主题、模型设置。
- CLI 宿主：工作区偏好、相对会话路径、凭证来源/endpoint；旧 flags/JSONL 与无默认 feature 编译。
- PTY：创建临时工作区和本机模型 fixture，实际创建文件/运行失败命令/运行子代理；断言真实内容、拒绝与取消时不存在副作用；退出恢复终端与下一进程状态。

## 3. 数据和副作用边界

测试不使用真实 API Key，不访问远端收费模型。新 fixture 使用假环境变量，不写系统钥匙串；旧 native fixture 仅使用独立随机账号并清理。临时数据位于 work/，用户 qwen-intro.html 不进入测试任务或提交。

## 4. 执行和失败处理

cargo test --workspace --locked；cargo clippy --workspace --all-targets --locked -- -D warnings；cargo fmt --all --check；headless/runtime check；scripts/build.sh。随后依次执行 acceptance_workbench.py、acceptance_approvals.py、acceptance_tui.py；失败先保存终端快照、HTTP body 和实际文件，再定位最小修复并复验相关路径。源码变更后使用更新后的 release 二进制执行最终交互。

## 5. 追踪与证据

REQ-WB-001..011 映射见 test-report.md 第二节，原始日志与精选证据见 evidence-manifest.md。CI 失败上传 approval/workbench 证据；真实模型、Windows UI、完整 GFM 等未测范围必须明示。

## 6. 未解决问题

无额外人工批准门槛；产品系统权限弹窗不能由测试伪装通过。真实供应商和 OS 变体后续按具体环境补充验证。
