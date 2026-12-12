# Mako 0.5.0 发布方案

## 授权与范围

2026-12-13 用户在确认最新分支 feat/collapsible-tools / ff8729c 后要求“好，把这个提交发布了吧”。授权将本次功能发为正式版本并沿用主干归并、GitHub Release 与官网分发流程。生产发布授权已明确；不增加服务、平台、费用或供应商数据操作。审批 approved，版本 0.4.1 → 0.5.0（MINOR）：工具折叠、可见思考与复制形成新的用户功能。

范围：ff8729c3352151509555432d34ce32d86f6e9683、必要版本元数据和本次复制/选择模式边界修复。原有 fix/input-cursor 等分支不混入候选。

## 双向影响与入口

用户入口：https://biubiuhu.github.io/mako/ → GitHub Releases v0.5.0 / macOS Apple Silicon CLI → 同仓库 SDK/Runtime/TUI → 用户配置的模型 API。git diff main...head 仅涉及客户端、流式事件、测试与文档，无远程服务配置、数据库、认证、队列或额外仓库依赖。反向从 SDK、Runtime 和模型入口回溯，同一路径可达官网与 CLI。

| 系统 | 决策 | 依据/来源 | 验证与回滚 |
|---|---|---|---|
| macOS 终端客户端 | 发布 | 同仓库 Cargo workspace，aarch64-apple-darwin，macOS 11+ | 本地 release_local、9 组 PTY、draft 真实下载与安装；必要时安装 0.4.1 或 update --version 0.4.1 --force |
| 官网 | 发布 | 同仓库 gh-pages:/，更新安装器固定版本、首页和版本说明 | 生产 Pages built commit 与页面字节、下载、真实安装；回退到 ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758 |
| Web 应用 | 不发布 | 无 Web 应用；官网仅静态产品介绍与下载 | 无 API、共享组件或持久化应用 |
| 移动 App | 不发布 | 无 iOS/Android 工程或商店入口 | 无移动产物 |
| 独立桌面 GUI | 不发布 | apps/mako-gui/README.md 明确尚未实现 | 不宣称 CLI 是独立 GUI |
| 模型服务/凭证/DB | 不发布 | 仅解析供应商返回的 reasoning_content/reasoning，未改供应商配置 | loopback fixture，不调用付费模型；无 DB/第三方副作用 |

## 验证与发布顺序

使用原生 Apple Silicon 本机、Rust/Python 和 loopback SSE fixture。先提交候选，release_local.sh 验证 fmt、Clippy、workspace、构建和无 Cargo 安装及 checksum/manifest；实际二进制运行 folding/launch/approvals/workbench/steering/planning/init/context/tui 和前版 P0 探针。复制验证 OSC 52 输出，F6 验证鼠标捕获切换；真实终端是否接受 OSC 52 由终端决定，F6 提供原生选择替代。

先验收 Release 草稿五资产：真实下载、源提交和 SHA-256、隔离安装及 folding/P0。Code PR #18 归并后确认源候选为 main 祖先且运行源码树相同，发布前执行带 release-matrix 的 preflight。公开同一批已验证资产，再推送官网提交，实际匿名下载、解压运行、官网安装和 0.4.1 → 0.5.0 updater 升级及固定版本重装。公开后至少两分钟主动复核 Release/tag/资产和 Pages 源码、页面与安装入口，执行 complete 门禁，归并发布记录并同步本地 main。

## 保护与兼容

不覆盖已发布 0.4.x tag/资产。API 为添加有默认实现的 provider 方法及新的进度事件，不更改请求/会话数据格式。真实模型是否输出可见思考取决于供应商；本次不验证真实付费模型。维持未签名/未公证状态，不修改系统安全设置。

用户三个未跟踪 HTML 字节写入 checkpoint.json，构建期间临时 info/exclude，结束恢复原配置；不纳入提交。本次主干保存点 codex/checkpoint-before-0.5.0。新建 worktree 如有则精确记录、保留证据后安全移除；其它需求分支和工作树不处理。

## 执行记录

候选/source、PR merge、官网 commit、草稿资产摘要、production Release/Pages、测试报告、完整门禁和归位证据随实际执行回填。当前未公开 0.5.0。

冻结 CLI source：4f89ff4d75d60cbe692ea1c7a428ee25fea41684，原始用户功能 ff8729c，发布版本与边界修复已包含；官网候选 c5e250db85306ffa29eb0ac2c5c0d3fc47b103a0。同一授权内的必要修复已自审并加入回归，范围仍为原功能的正式发布。


## 草稿验收与主干映射

实际冻结构建来源 984824f0a847b31e4f9152b1886e5699892600db（以 manifest 为准；前述 4f89ff4 仅为中间修正，正式构建包含其后文档提交）。Code PR #18 merge bd3e7949c6180665e81c5376d1048a9d2cebb1fe。候选为远端 main 祖先，Cargo、apps、crates、install.sh 逐树相同；其后仅验收脚本调整底栏等待文案。9 组 PTY、141 项测试、P0 和恢复会话探针通过；草稿五资产实际下载、校验、隔离安装、folding 与 P0 均通过。测试报告见 ../05-testing/test-report.md。

官网候选 c5e250db85306ffa29eb0ac2c5c0d3fc47b103a0，仅在既有 gh-pages 发布分支维护，无托管迁移。主 Agent 自审通过，本次生产授权沿用用户发布 ff8729c 功能的指令。


## 生产核销

v0.5.0 于 2026-12-12T16:30:45Z 公开，资产 source 984824f0a847b31e4f9152b1886e5699892600db 与主干 merge bd3e7949c6180665e81c5376d1048a9d2cebb1fe 映射一致；官网 built c5e250db85306ffa29eb0ac2c5c0d3fc47b103a0。实际匿名下载、tar 解压运行、官网安装、0.4.1 原生升级与 0.5.0 强制重装通过，所有安装字节与 manifest 一致。正式程序 folding/P0/resume 和启动/审批/工作台 PTY 通过。

2026-12-12T16:34:28.170586+00:00 主动观察，官网部署后超过 199 秒，Release/tag/资产 ID 与摘要、Pages source、首页/安装器/manifest 无漂移。Release PR #19 承载证据，完整门禁通过后归并，再同步 main。未扩大到其它需求分支。


## 完整门禁结果

带 --release-matrix 的 check_release_integrity.sh --stage complete 已退出 0，passed=true、completionAllowed=true。发布矩阵和回归/观察/来源/工作树证据全部通过，状态 complete。Release PR #19 归并后在同步的 main 上再次检查，并恢复本地 info/exclude；最终仅保留原有三个用户 HTML 未跟踪文件。原始完成回执 work/release-0.5.0/completion-gate.json，最终归位回执 final-reconciliation.json。
