# 分发证据清单

## 正式发行与官网（2026-12-11）

- GitHub Release：https://github.com/BiuBiuHu/codingAgent/releases/tag/v0.4.0；源码/tag 2ab1f7f12b64826842e5b3bad27bed6ded5b3ee7，五资产不可变。
- 官网：https://mako-code.cgj9m4xyjr.chatgpt.site；Sites source 905b3f78ca03307c48303617b2976265b2fc7990，deployment appgdep_6b1b522214508191ba96cf6473396832；版本与 CLI 同为 0.4.0。
- 正式构建 work/release-0.4.0-main-build.log；草稿/正式/匿名镜像分别保存在 work/release-draft-0.4.0、work/release-published-0.4.0、work/site-public-downloads。
- 实际更新日志 work/release-0.4.0-update-retry.log；公开下载校验 work/site-public-verification.json；浏览器下载 work/mako-browser-download.tar.gz；源码/站点归档 work/mako-website-deploy-v3.tar。
- 所有公开二进制与 GitHub Release 同字节，源码仓库保持 private；未触发 Actions，未产生付费模型请求。


正式观察证据：work/release-observation.json；01:20:36 → 01:25:53 UTC 超过两分钟，主动匿名页面/资源/下载与官网终端脚本安装通过，无源码/tag/摘要漂移。Sites 近十分钟错误日志为空。正式资产留存 dist/release-0.4.0；临时构建 worktree 已移除，记录 worktree 待 PR #14 合并后移除。

## 当前范围与验证（2026-12-11）

发行范围收缩为 macOS Apple Silicon，本地构建为默认入口；下文五平台记录为历史证据，已由[当前发布方案](../06-ops/release-plan.md)替代。

- `./scripts/build.sh`：本机 release 构建通过，`file dist/mako` 确认为 Mach-O arm64。
- `python3 scripts/test_distribution.py --binary dist/mako`：隔离目录安装、无 Cargo PATH、固定版本/重复安装、摘要错误/重复摘要、网络失败、错误版本、链接目标、带空格路径、PATH 幂等均通过；新增 Intel macOS、Linux 与 Windows 平台拒绝通过。
- 临时目录中的真实二进制包装与验证通过：五个资产、固定版本安装脚本、tar 包内容/字节、manifest/安装字节摘要；损坏二进制、非支持 target、旧平台残留文件、缺失平台均被拒绝。测试产物已随临时目录清理，不作为正式发布候选。
- 四个 workflow YAML 解析通过，触发器均仅包含 workflow_dispatch；编译/安装验收 runner 均为 macos-26。shell 语法、Python 编译与 git diff --check 通过。
- `./scripts/release_local.sh` 在当前含未提交修改的工作树中按预期拒绝运行。随后在干净 worktree 的 7bda7b349283334accc382d1ad9a75320ac3d706 上完整运行通过；预览包归档为 dist/main-ready-preview-7bda7b3，日志为 work/main-readiness-local-release.log，尚未上传。

本次没有触发 Actions、上传、修改 GitHub 付费配置或发布版本。工作流修改提交推送后才影响远端自动触发。

## 主干归并验证（2026-12-11）

Code PR #4 统一承载当前分支已整合功能及待提交修复。当前报告见 [test-report](../05-testing/test-report.md) 与 [code-review](code-review.md)。Rust 125 passed、0 failed、1 ignored，fmt/Clippy/release/headless/Runtime 检查、七组 PTY、安装与七个 smoke 自测均通过。日志位于 work/main-readiness-*.log。未触发 Actions，未调用真实模型。

保存点：work/checkpoints/main-readiness-20261211-085118，包含 tracked.patch、原状态与未跟踪 HTML/本地发版脚本备份和 SHA-256。三个 HTML 不提交、不删除。

## 版本历史
v1 · 2026-12-10 · 初始实施证据；最终结果持续补回当前文档。

## 当前决策
失败不得标记发布成功。认证只记录权限范围，不记录令牌。无付费模型请求。

| 需求 | 命令/入口 | 证据 | 当前结果 |
|---|---|---|---|
| DIST-001/005 | cargo test --workspace --locked | work/distribution-tests.log | 69 pass，1 原生凭证测试按既有策略忽略 |
| DIST-001 | cargo clippy --workspace --locked --all-targets -- -D warnings | work/distribution-clippy.log | 通过 |
| DIST-001 | cargo fmt --all --check | 本地命令 | 通过 |
| DIST-002/003 | 安装/下载 fixture | scripts/test_distribution.py、update.rs 单测 | 网络与摘要单测通过；release 安装待构建 |
| 保存点 | git pull --ff-only / git switch -c | work/checkpoints/cli-distribution | 已同步，旧 HTML 已备份 |

五平台 CI、draft/production API、真实授权安装、更新重装与清理将在发布阶段补齐。GUI、收费模型、musl/32 位、系统证书与移动端不适用本次 CLI 发行。

## v2 Mako 本地证据
- `work/distribution/mako-tests.log`：71 passed，1 ignored；新旧配置兼容回归。
- `work/distribution/mako-clippy.log` / `mako-headless.log` / `mako-build.log`：通过。
- `mako-install.log` / `mako-launch.log` / `mako-approvals.log` / `mako-workbench.log`：真实 release 程序、隔离安装/无 Cargo 启动、真实工具/本地模型/PTY 通过。
- 前置五平台 CI：https://github.com/BiuBiuHu/codingAgent/actions/runs/48439077913；Windows fixture 失败日志 `work/distribution/ci-failed-before-brand.log` 已归因/修复，不标为通过。
- 品牌前保存点：1ca88f1319cff687a7b59bd855fea72ff17e4eb2；现有 qwen-intro.html 仍不提交。

发布校验脚本 fixture：五种包装格式/14 资产、版本固定、PowerShell 5 BOM、manifest/安装字节 SHA 与损坏 bootstrap 拒绝通过。该 fixture 复用本机程序，仅证明包装协议；架构证据来自五平台原生 CI。正式 Verify published release 工作流在发布后使用真实 API/下载/安装/update --force，无 Cargo PATH。

最终官网源 905b3f78ca03307c48303617b2976265b2fc7990 / version 3，公开 install-mako.sh 经真实匿名下载、安装、启动与原安装器 fixture 边界回归通过；浏览器 quarantine 手动确认路径单列，不自动解除隔离。最终观察 work/release-observation.json，移动安装页 work/mako-site-final-install-mobile.png。
