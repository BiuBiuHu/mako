# 分发证据清单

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
