# CLI 发行实施计划

当前方案已于 2026-12-11 收缩为 macOS Apple Silicon 本地构建，详见[发布方案](../06-ops/release-plan.md)。下文保留历史实施记录，五平台步骤已被当前方案替代。

## 版本历史
| 版本 | 日期 | 内容 | 原因与影响 |
|---|---|---|---|
| v1 | 2026-12-10 | 建立发行、安装、升级闭环 | 终端用户无需 Rust |

## 当前决策
采用 GitHub 原生 Actions 矩阵与 Releases；macOS ARM64/x64、Linux glibc ARM64/x64、Windows x64 五个平台原生构建。发布压缩包和供安装/更新使用的独立二进制，统一 SHA256SUMS 与 manifest。用户于 2026-12-10 确认采用 Mako：统一命令/包/界面/资产名，保留旧配置、会话、凭证与源码启动入口兼容。

研究了 [cargo-dist](https://axodotdev.github.io/cargo-dist/book/reference/config.html) 和其实验性 [updater](https://axodotdev.github.io/cargo-dist/book/installers/updater.html)。其生成式流水线适合标准开源应用；本项目需要私有仓库、明确草稿验收与主干来源核对，因此保留小型原生流水线。Windows 子进程采用 [process-wrap 8.2.1](https://docs.rs/process-wrap/8.2.1/process_wrap/) 的 Job Object，保留 Rust 1.85 MSRV（最新 11.1.0 要求 1.88）。通过挂起、关联作业、恢复避免取消后孙进程继续写入；增加超时/取消副作用测试。复用 [self-replace](https://docs.rs/self-replace/latest/self_replace/) 处理 Windows 正在运行的程序替换，不自行实现 Windows 文件锁协议。下载遵守 [GitHub Release Assets API](https://docs.github.com/en/rest/releases/assets)。[官方 runner 列表](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) 提供所需五种原生机器。

## 项目发现与保存点
单仓库 Cargo workspace（SDK/Runtime/TUI/CLI）；Rust、Cargo、gh 可用。入口 ./mako 和 apps/mako；CI 为 Rust CI。原分支 main，基线 5c0c991e0baf5603fa3e1e2146a998b39610a339，已 git pull --ff-only 并新建 codex/cli-distribution。保存点 work/checkpoints/cli-distribution/；原有未跟踪 qwen-intro.html 单独备份，保持不变且不提交。无服务端、DB 或生产配置迁移。

## 变更影响与约束
- CLI：新增 update --check / --version / --force；无参数启动 TUI。升级只替换正在执行的二进制，不访问模型、会话或 API Key。
- 下载：HTTPS GitHub API、固定仓库、校验目标与摘要；令牌只通过请求头传递，不保存、不输出。私有仓库 Unix 初装可以使用已授权 gh；原生 updater 也支持 GH_TOKEN/GITHUB_TOKEN。
- 安装：用户目录，无 sudo；SHA 不匹配或下载失败保留旧文件；自定义目录，PATH 提示/用户级配置，重复安装等同更新，版本固定可回滚。
- SDK/Runtime/TUI：契约保持；跨平台构建覆盖现有 cmd/sh 分支。
- 发布：Code PR 通过后合入 main；从精确主干提交构建草稿，五平台验收后才发布同一草稿。已发布版本禁止覆盖。

## 顺序、验收与失败处理
1. 实现包装脚本与安装/升级；本地假 GitHub 服务验收成功、损坏、缺包和网络失败，旧包不得损坏。
2. 提交 Code PR，五平台原生构建和运行测试，Unix PTY 回归，失败读日志并修复。
3. 冻结 main merge commit，Release PR 持续记录；流水线生成 draft + 产物映射，下载后实际安装启动及更新检查。
4. 发布 v0.4.0，验证正式下载入口、五平台资产摘要、授权安装与回滚路径，观察并归位。

## 风险与回滚
0.3.0 → 0.4.0 为 MINOR（新增完整分发与升级场景）。Linux 包要求 glibc 2.35+；凭证持久化需要桌面 Secret Service，服务器可用环境变量。macOS/Windows 暂无开发者代码签名，说明平台提示；不修改凭证库 ACL。发布前失败删除未公开草稿可重建；发布后不改同版本资产，撤回 latest 并出修复版本。用户可 --version 固定旧版安装/更新（降级须 --force）。

## v2 品牌实施与失败归因（2026-12-10）
用户明确“好，就用Mako”，品牌范围延续本需求；品牌前保存点 1ca88f1319cff687a7b59bd855fea72ff17e4eb2。当前目录/包统一为 apps/mako、crates/mako-*，终端命令 mako；新项目目录 .mako，旧 .han-agent 配置/技能/会话可读且不删除，凭证服务标识不变。历史验收文档不批量改写；仓库 URL 不变，未执行 crates.io 发布。
上一轮五平台编译/原生 Rust 测试均通过，Unix 四个平台安装/PTY 通过；Windows 安装 fixture 的 `$script:` 状态被子脚本作用域遮蔽，导致模拟 release 缺包。测试状态已改为唯一前缀测试变量并在 finally 清理，等待同一入口原生复验；不将该失败记为安装功能成功。

## Runner 可用性调整（2026-12-10）
最终候选 8544753 的 macos-15 ARM job 长时间未分配 runner（runner_name 为空），已通过官方 runner 列表确认 macos-26 ARM 可用并切换池；保留 aarch64 target 强校验与 MACOSX_DEPLOYMENT_TARGET=11.0。不是降低架构/测试门禁。Windows 原生测试持续跟踪；tag 预检网络失败必须失败关闭，不能将请求错误当成 tag 不存在。
