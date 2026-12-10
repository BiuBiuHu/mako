# Mako 0.4.0 发布方案

## 版本历史与授权
| 方案 | 日期 | 环境 | 状态 | 来源与范围 |
|---|---|---|---|---|
| v1 | 2026-12-10 | GitHub Actions preview artifacts → GitHub Release production | approved（范围），候选待冻结 | 用户“把 GitHub Release、跨平台预编译包、一键安装和升级流程都补齐，让别人不用装 Rust 就能用，按照 opc-skills 推进” |

上述指令授权实现、测试、合并和发布此 CLI 功能，不授权修改仓库可见性、添加付费签名服务、发布 GUI 或文章。Preview 为 PR 精确提交生成的 CI artifact；Production 为合并 main 后精确提交构建的 draft，同一草稿验收通过后发布。候选变更需重新技术评审并更新本记录；已有同范围实施发布授权不重复询问。

用户补充授权：2026-12-10“好，就用Mako”，同次候选统一品牌/命令/包名/目录并保留旧项目配置和凭证兼容；仓库 URL 与私有权限不变。

版本：已有源码 0.3.0，尚无正式 Release；新增完整分发场景，因此目标 MINOR 0.4.0。Cargo workspace/path version、lock、tag、manifest、--version 一致；不做 1.0 稳定承诺。现有协议/项目配置/模型 Key 兼容，无数据迁移。

## 当前决策与调用链
[入口事实源](runtime-entry-inventory.md)。Code PR #4：https://github.com/BiuBiuHu/codingAgent/pull/4；Release PR 待从同步 main 创建。

依赖闭包扫描：Cargo workspace + CLI main/update → reqwest/GitHub Release → checksums/binary → self-replace；安装器 → 平台独立资产 → 本地用户 PATH。SDK 命令执行增加 Windows Job Object，与既有审批、取消契约相连，故回归 SDK/runtime/protocol/Unix PTY。没有其他仓库或后台服务。原有未跟踪 qwen-intro.html 保持字节不变，已备份，非候选输入。

| 系统 | 决策 | 验证与依据 |
|---|---|---|
| macOS ARM64 / Intel CLI | 发布 | 两个原生 runner + 安装 + PTY + 包内版本 |
| Linux ARM64 / x64 CLI | 发布 | Ubuntu 22.04 原生 runner + 安装 + PTY，glibc 2.35+ |
| Windows x64 CLI | 发布 | 原生 runner + cmd/Job Object 取消超时 + PowerShell 安装 |
| SDK/Runtime/TUI | 随 CLI 发布 | 无独立仓库/服务器；workspace 契约回归 |
| 模型 provider / Keychain | 不发布（证据） | 无服务端修改，无真实付费请求，无凭证迁移 |
| GUI/Web/移动端/DB/callback | 不适用 | 尚无交付实体或依赖；本功能是 CLI 分发 |

## 顺序、冻结与门禁
1. Code PR 的五平台 preview artifact 全绿；本地 installer/网络失败/摘要/PTY 报告回填。失败停止。
2. 合并 Code PR；同步 main，冻结 merge SHA。从同步 main 创建仅文档 Release PR，保持 open。
3. main 精确 SHA workflow_dispatch 0.4.0；流水线禁止其他分支/版本错配/覆盖既有版本，五平台成功才创建 draft。manifest 每行的源码 SHA 与 main SHA 相等。
4. 下载 draft 全部资产到隔离目录，逐个核对 SHA256SUMS、manifest、五种 archive；macOS ARM 实际安装程序启动 TUI/工具 fixture；检查无 Cargo、无生产 Key。允许从 draft 下载验收，不将 draft 设置为 latest。
5. 原 draft 发布为正式 v0.4.0；固定 tag/最新 API/commit/14 个资产核对；用授权用户从正式入口安装、--check、--force 重装并复核字节。Windows/Linux 真实原生功能由同一来源流水线覆盖，正式资产摘要必须与本次 draft 构建产物一致；执行 Verify published release 工作流，五个平台从正式 Release 实际安装、检查更新、原生强制重装并核对已安装字节，不使用 mock 网络。
6. 观察至少两分钟并重复只读元数据/下载/更新探针，检查副作用仅隔离用户安装目录、真实账户权限不变、没有其他版本/资产漂移。
7. 回填测试与发布证据，合并 Release PR；验证 origin/main 包含候选，pull --ff-only，保留主工作树与原有用户文件，清理仅本次已用完分支/工作树。

## 回滚与失败处理
草稿失败可在未公开状态撤回重建，不把失败草稿发布。正式已公开资产不覆盖、不移动 tag；P0/P1 停止核销，撤回 latest/标记问题并发布适当版本修复。用户通过固定版本安装或 update --version 旧版 --force 回滚；此次首个 Release 没有历史公开版本，前置源码保存点仍是 0.3.0 commit 5c0c991e0baf5603fa3e1e2146a998b39610a339。安装失败旧程序不动，首次失败无有效新程序。无 DB 回滚。

## 当前核销
状态 impact-mapped / preview-verifying。生产冻结 SHA、workflow ID、资产 manifest、正式元数据、观察窗口、Release PR、最终归位均待技术证据回填。不适用：DB after（无 DB，改为隔离目录/凭证不变断言）、生产模型账号（无模型变更，使用本地 fixture）、回调/DNS（无此实体）、独立代码签名（暂无证书）。原生凭证存储不改变权限，升级后平台可能再次提示可信来源。
