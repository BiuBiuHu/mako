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
