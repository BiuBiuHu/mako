# 分发自审

## 当前主干候选自审（2026-12-11）

对象：Code PR #4，codex/cli-distribution → main；范围为已整合的 0.4.0 功能及本次未提交修复。用户“好，咱们准备发布到主干吧”授权提交、更新 PR 和主干归并；本轮不创建正式 Release，不触发 Actions，不变更仓库权限与付费设置。原生凭证、用户工作文件保持既有边界。

审查者：本次主 Agent 自审；不声称外部 reviewer 批准。结论：主干归并通过，依据当前测试报告，无已知阻断项。

- 分支包含 grep/glob、上下文压缩、待办/计划、/init、插话与上下文用量；CLI/SDK/Runtime/TUI 契约及权限路径由 workspace 测试和七组 PTY 回归覆盖。
- 待提交修复包括默认启动新会话并保留模型偏好、运行中等待动画、同厂商多模型选择/滚动/冷启动、各官方入口模型列表和 Qwen3 请求去掉 Qwen4 摘要参数；自定义网关与自定义列表保持显式配置优先。
- 发布与验收仅 aarch64-apple-darwin；压缩包、独立程序、安装器、manifest 与摘要共五个资产，拒绝残留多平台资产。所有 workflow 仅手动触发，发布默认走本地脚本。
- 安装/更新仍先验证摘要与版本，再替换当前程序；旧凭证和会话兼容，不写入 GitHub/模型令牌。未跟踪的三个 HTML 文件不提交。
- 版本保持 0.4.0，依据完整新增分发与 Runtime 能力，不重复消耗正式版本号。主干归并不代表对外安装包已经发布。
- GitHub 暂无此候选的云端检查结果，额度不足以本地验证代替；本次不启用自动合并或绕过受保护分支要求。若服务端要求额外审批/检查，则保持 PR open。

回滚：保留归并前 main 的 5c0c991e0baf5603fa3e1e2146a998b39610a339 和本地保存点；主干故障使用正常 revert，不重写远端历史。正式安装包另按 release-plan 的固定版本回滚策略执行。

## 版本历史
v1 · 2026-12-10 · 实现后自审，首次可安装发行。

## 历史决策与范围
保持产品当前名称、私有可见性与既有协议。升级逻辑只在 CLI host；SDK、Runtime 不依赖 GitHub 或 updater。成熟 self-replace 处理 Windows 文件替换。

已检查固定仓库/API origin 才发送令牌，跨 origin 重定向由 reqwest 丢弃 Authorization；不记录 token/response body；严格版本、目标匹配、长度上限与唯一摘要；先校验并运行 --version，再原子替换。安装在用户目录，失败与符号链接目标不会损坏旧文件；权限默认不变。CI 草稿仅 main 精确 commit，已有版本禁止覆盖，五平台都成功才能组装；私有仓库不伪造匿名安装能力。

## 验证与残余项
本地 workspace 测试、fmt、Clippy 已通过。真实 release 模式安装和五平台原生 runner 待验收，以 test-report 为最终结论。代码未接入签名/公证证书，SHA 校验依赖 HTTPS/GitHub 信任；不声称独立签名。Windows 发行检查发现既有命令取消只停止直接进程，已通过成熟 process-wrap Job Object 增加后代清理，并加入原生取消/超时副作用测试。原有 qwen-intro.html 不纳入提交。

## v2 Mako 品牌自审
CLI/包/目录/TUI/提示词/安装资产统一为 Mako。旧 keyring service 有意保留；旧 `.han-agent/ui.json` 只读恢复并保留会话相对路径，新设置写 `.mako`。旧项目 skills 在新目录之前扫描，新目录同名覆盖有诊断。旧 `./han-agent` 只转发新启动器；当前手册改名，历史测试记录保持原事实。PowerShell 源码保留 BOM 以兼容 Windows PowerShell 5.1；Windows 安装测试使用系统 PowerShell，无 Cargo PATH。

最终发布自审追加：每个平台打包时核对 checkout SHA 与原生 rustc host，既有版本/tag 禁止复用，updater 强制 HTTPS（仅单测 loopback 使用 HTTP）。PowerShell 5.1 将 File.Replace 第三个 `$null` 参数绑定为空字符串，真实重复安装失败；已改为同一临时目录中的有效备份路径，保留原子替换和失败保留旧文件。再次原生通过前不发布。工作流静态 actionlint 通过。
