# Mako 0.4.1 发布方案

## 授权与候选

2026-12-12 用户：“好，你发布新版本吧，然后合并到主干”。授权本次交互修复分支发布正式补丁版本并归并主干，沿用 Apple Silicon 本地构建和 GitHub Releases/Pages 分发。状态 approved；无额外费用、数据库迁移或模型供应商配置修改。

上一正式版 0.4.0，本次 0.4.1（PATCH）：修复已有任务继续、超时、消息和审批交互。源码候选 2488cecee938372e77239b1ef0536a6e94cd361f，Code PR https://github.com/BiuBiuHu/mako/pull/15 。先准备并验收 Release 草稿，归并候选后公开同一批资产，最后归并发布记录。

## 变更来源与影响面

基线 dd2b8fb，交互实现 2283eda，版本与发布说明 2488cec。检查 `git diff origin/main...HEAD`：CLI/SDK/Runtime/TUI 同仓库，provider 仅客户端请求等待语义变化，无新服务、回调、数据库、队列或迁移。GUI 目录仅接入规划，未实现桌面 GUI；无 Web 应用或移动客户端。官网由 gh-pages 分支维护，当前固定下载 0.4.0，必须同步至 0.4.1。

## 关联系统矩阵

| 系统 | 决策 | 入口/范围 | 依据与顺序 |
|---|---|---|---|
| macOS 终端客户端 | 发布 | GitHub Release v0.4.1，aarch64-apple-darwin | CLI/SDK/Runtime/TUI 含本次全部行为；本地构建、草稿下载、安装和 PTY 验证后公开 |
| 官网 | 发布 | https://biubiuhu.github.io/mako/ | 同仓库 gh-pages 分支；更新首页、说明和固定版本安装脚本，Release 可下载后推送 |
| Web 应用 | 不发布 | 无此交付实体 | Cargo workspace 为终端/Runtime，网站仅产品介绍与下载 |
| 移动 App | 不发布 | 无此交付实体 | 无 iOS/Android 工程或商店入口 |
| 独立桌面 GUI | 不发布 | 无此交付实体 | apps/mako-gui/README.md 明确尚未实现 |
| 模型服务/凭证/数据库 | 不发布 | 用户自配模型 API，系统钥匙串 | 无供应商部署与配置变化；验收使用 loopback fixture，不调用付费模型 |

当前真实源仓库为 BiuBiuHu/mako（public，旧 codingAgent 地址重定向）；官网 Pages legacy 源为 gh-pages:/，此前 Sites 地址已非当前文档指定入口。反向检查：官网 → 同一 Release → CLI → 本地 Runtime/SDK → 用户配置的 API；无额外部署依赖。

## 验证与来源映射

`./scripts/release_local.sh` 完成 fmt、Clippy、workspace 测试、release build、无 Cargo 安装和 manifest/SHA-256 核验。输出五个资产位于 dist/release-0.4.1；完整原始日志保留 work/release-0.4.1。

预发使用 GitHub draft Release，安装至隔离目录；不修改用户 ~/.local/bin 或 shell 配置。验收启动、审批、工作台、计划、上下文、初始化、运行中插话及本次 P0 行为。候选源码/版本/摘要在上传、草稿下载和公开后逐次核对；归并后核对候选为 main 祖先且运行源码树无变化。

生产验证实际公开安装脚本、压缩包、manifest、摘要、内置 update --check 与 --force 重装，并在真实下载程序上执行 PTY/P0 合成探针。观察窗口至少 2 分钟后再次核对 Release/tag、Pages 源提交、页面版本和安装入口。

## 回滚与边界

保留 v0.4.0 tag 和五个资产不可变。安装旧包或 `mako update --version 0.4.0 --force` 回滚；官网可恢复上一 gh-pages 提交。P0/P1 回归失败停止公开或核销。无 DB 数据动作；本地测试文件只在 fixture 目录。尚未签名/公证的状态维持不变。

三个用户未跟踪 HTML 文件已记录 SHA-256，暂通过本地 info/exclude 排除构建源检查；不纳入提交，最终恢复原排除配置并核对字节。保存点 codex/checkpoint-interaction-p0-20261212。本次结束回到 main 并同步远端。

## 发布核销

当前状态：candidate-frozen；后续实际草稿、PR merge SHA、公开时间、Pages 源提交、回归和门禁结果回填本文件及测试报告。


## 草稿通过与主干归并

133 项测试和 8 组 PTY（含系统钥匙串）通过；实际草稿安装和 P0 探针通过。PR #15 已 merge：9ac10198d80c0742a82b9a9e6a07525812751d5e。候选 2488cecee938372e77239b1ef0536a6e94cd361f 为远端 main 祖先，`git diff` 核对 Cargo、apps、crates、scripts、install.sh 与 merge commit 无差异，属于同一已验证构建映射，无需替换资产。官网候选 ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758 从 gh-pages bbf012c 派生，未公开；官网仍使用既有独立发布分支 gh-pages，未改变托管方式。

发布输入：五个草稿资产与本地 dist/release-0.4.1 摘要一致。生产批准沿用用户本次发布及合并指令，范围和候选运行代码无变化；测试报告见 ../05-testing/test-report-0.4.1.md。


## 生产路径验证

v0.4.1 于 2026-12-12T09:22:28Z 正式发布，五资产未重建、未替换。实际匿名下载、官网一键安装、压缩包解压运行、旧版原生升级与强制重装均通过；安装字节与 manifest 一致。正式程序启动/审批/工作台和 P0 探针通过。官网 Pages built source ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758，线上三份文档与源码相同。Release PR https://github.com/BiuBiuHu/mako/pull/17 保持 open，待观察和完整门禁。

发布前完整门禁 preflight 已退出 0，报告 work/release-0.4.1/preflight.json。Web/移动/独立 GUI 无交付实体；模型服务和数据库不部署。


## 观察核销

2026-12-12T09:25:13.339727+00:00，官网部署后 139 秒再次主动复核，公开入口、源码映射、Release/tag/五资产和 Pages 内容无漂移；旧版升级与新版本重装通过。数据检查不适用（无服务端/DB），受控客户端使用真实下载资产与本地模型 fixture，测试副作用仅在隔离目录。未调用真实付费模型。

最终核销文件：release-matrix-0.4.1.json、artifact-evidence-0.4.1.json、observation-0.4.1.json、reconciliation-0.4.1.md。发布记录合并后回到 main，保留原始三个用户 HTML。


## 完整门禁结果

带 --release-matrix 的 check_release_integrity.sh --stage complete 已退出 0，报告 passed=true、completionAllowed=true；本次完整矩阵证据通过，状态 complete。发布记录 PR #17 随后归并并同步 main，再在最终 main 上复验同一完整门禁。原始报告：work/release-0.4.1/completion-gate.json。
