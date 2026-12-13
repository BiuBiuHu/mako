# Mako 0.5.1 发布方案

## 授权与版本

2026-12-13 用户针对 fix/reasoning-fragments / dcc6b2c 要求“好，把这个修复也发布了，然后合并到主干”。批准本次补丁正式发布与主干归并，沿用 GitHub Releases 和官网安装路径。状态 approved；0.5.0 → 0.5.1（PATCH），只修复已有思考流显示，不加入其它分支或功能。

## 影响与入口闭包

官网 https://biubiuhu.github.io/mako/ → 官方 GitHub Release → macOS Apple Silicon CLI（SDK/Runtime/TUI 同仓库）→ 用户配置的模型 API。变更扫描 main...head 仅 SDK 空字符串过滤、TUI 首段空白判断、单元/PTY 与文档，无其它服务、认证、DB、队列、配置或仓库依赖。反向从 SDK/TUI 回溯至 CLI/官网路径可达，无孤立下游。

| 系统 | 决策 | 依据与验证 |
|---|---|---|
| macOS 终端客户端 | 发布 | aarch64-apple-darwin / macOS 11+，空片段不切断思考；本地打包、草稿真实下载、Qwen SSE/核心 PTY |
| 官网 | 发布 | 同仓库既有 gh-pages:/，同步 0.5.1 版本、下载、固定安装器与说明；核对 Pages built 源提交、页面字节和实际安装 |
| Web 应用 | 不发布 | 仓库没有 Web 应用，官网只介绍/下载，无应用 API 或共享组件 |
| 移动 App | 不发布 | 无移动工程、商店或客户端入口 |
| 独立桌面 GUI | 不发布 | apps/mako-gui/README.md 明确尚未实现 |
| 模型服务/凭证/DB | 不发布 | 不修改供应商配置或远程服务；仅客户端解析，全部验收用 loopback fixture，无 DB/第三方数据动作 |

## 验证与顺序

提交版本/文档后运行 release_local.sh：fmt、Clippy、workspace、release build、无 Cargo 安装及 manifest/SHA-256。实际二进制运行 qwen_reasoning、folding、launch、approvals、workbench、steering、planning、init、context、tui；另验证前版 P0 与恢复会话。Qwen 风格 fixture 包含空 content、细碎思考、null 切换、工具参数分片和 usage-only 块，检查思考块数/字数、保存与回放、最终答案。

先上传并真实下载 Release 草稿，隔离安装、校验五资产和 Qwen/折叠/P0。Code PR #20 通过后归并，确认候选在 main 且运行源码映射一致，执行带 release-matrix 的 preflight；公开同一批已验收资产，再同步官网。生产匿名下载、tar 运行、官网安装、0.5.0 → 0.5.1 updater 和固定版本重装，正式客户端执行 Qwen/折叠/核心 PTY/P0/恢复。至少两分钟主动观察后执行 complete 门禁，归并发布记录并切 main 同步。

## 回滚、兼容与保护

0.5.0 原始 tag/资产保持不可变；固定版本安装或 mako update --version 0.5.0 --force 回滚。官网回退到 c5e250db85306ffa29eb0ac2c5c0d3fc47b103a0。协议/会话格式不变，空/首段空白不作为正文开始；不承诺真实付费模型验收，不修改系统安全设置，签名/公证状态不变。

三个用户未跟踪 HTML 的 SHA-256 已存 checkpoint.json，构建期间临时 info/exclude，最终恢复原配置并复核字节。不删除其它需求分支或工作树。本次保存点 codex/checkpoint-before-0.5.1；安装/模型 fixture 与用户数据隔离。

## 执行核销

来源以 dist/release-0.5.1/release-manifest.json 冻结；后续回填 source、PR merge、Pages source、草稿/生产/回归、观察、矩阵和本地归位证据。当前尚未公开 0.5.1。


## 草稿验收与主干映射

实际冻结构建来源 60ee30d7db353bce1fb92f50019ce320b387e83e（以 manifest 为准）。Code PR #20 merge 9b93f3c8860ae40d43498e7d807b774893c93feb。候选为远端 main 祖先，Cargo、apps、crates、install.sh 逐树相同；构建后的发布记录仅文档，不改变运行源码。10 组 PTY、141 项测试、P0 和恢复会话探针通过；草稿五资产实际下载、校验、隔离安装、folding 与 P0 均通过。测试报告见 ../05-testing/test-report.md。

官网候选 4e590b0e205651745ed7e782371c10d6a201ac18，仅在既有 gh-pages 发布分支维护，无托管迁移。主 Agent 自审通过，本次生产授权沿用用户发布 dcc6b2c 修复并合并主干的指令。


## 生产核销

v0.5.1 于 2026-12-13T00:55:51Z 公开，资产 source 60ee30d7db353bce1fb92f50019ce320b387e83e 与主干 merge 9b93f3c8860ae40d43498e7d807b774893c93feb 映射一致；官网 built 4e590b0e205651745ed7e782371c10d6a201ac18。实际匿名下载、tar 解压运行、官网安装、0.5.0 原生升级与 0.5.1 强制重装通过，所有安装字节与 manifest 一致。正式程序 Qwen/folding/P0/resume 和启动/审批/工作台 PTY 通过。

2026-12-13T00:58:48.355685+00:00 主动观察，官网部署后超过 154 秒，Release/tag/资产 ID 与摘要、Pages source、首页/安装器/manifest 无漂移。Release PR #21 承载证据，完整门禁通过后归并，再同步 main。未扩大到其它需求分支。


## 完整门禁结果

带 --release-matrix 的 check_release_integrity.sh --stage complete 已退出 0，passed=true、completionAllowed=true。回归、观察、来源、逐系统和工作树证据通过，发布状态 complete。Release PR #21 核销合并后在 main 上再次运行完整门禁，同步远端并还原 info/exclude；原始 HTML 字节保留，最终回执 work/release-0.5.1/final-reconciliation.json。
