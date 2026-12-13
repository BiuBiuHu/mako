# 发布、安装与自更新：技术方案

## 0. 版本历史

| 版本 | 日期 | 变更内容 |
|---|---|---|
| v1.0 | 2026-12-13 | 初版技术方案：按 0.7.0 main 分支代码补写。同目录已有 `implementation-plan.md`、`code-review.md`，`../06-ops/` 有发布计划与发布说明；本文侧重原理与取舍 |

## 1. 一句话结论

Mako 以**单个静态可执行文件**发布到 GitHub Releases，当前唯一正式目标是 macOS Apple Silicon（`aarch64-apple-darwin`），其它平台源码保留但不发布。每个发布包含独立二进制、压缩包、`SHA256SUMS` 和 manifest；macOS 二进制有 Developer ID 签名并经过公证。三条安装/升级路径——`install.sh`、`install.ps1`、`mako update`——遵循同一套校验链：**下载 → 核对 SHA-256 → 核对签名 → 试运行 `--version` → 原子替换**，任何一步失败都不动旧程序。安装和更新不需要 Rust、Cargo 或 Python，也不触碰会话、配置和凭证。

## 2. 要解决的问题

1. 用户（包括没有 Rust 环境的人）要能一行命令安装、一行命令升级。
2. 下载的二进制要可信：防止传输损坏、被篡改、拿到别的平台的包。
3. 升级失败不能把用户留在“程序坏了”的状态。
4. macOS Gatekeeper 会拦截未签名、未公证的程序。
5. 仓库曾是私有仓库，下载需要认证，但令牌不能泄露到非 GitHub 的地址。
6. GitHub Actions 额度用完时仍要能发布（本地构建路径）。

## 3. 发布产物与流水线

```mermaid
flowchart LR
  SRC["冻结的 40 位源码 SHA"] --> BUILD["cargo build --release --locked<br/>fmt / clippy -D warnings / test"]
  BUILD --> SIGN["macos_sign.sh：临时钥匙串中<br/>Developer ID 签名"]
  SIGN --> PKG["package_release.py<br/>.bin + .tar.gz + 平台 manifest"]
  PKG --> QA["无 Rust 安装验收 test_distribution.py<br/>PTY 验收 acceptance_*.py"]
  QA --> NOTARY["notarize_macos.py：Apple 公证<br/>回执与文件绑定"]
  NOTARY --> FINAL["package_release.py --finalize<br/>SHA256SUMS + release-manifest.json"]
  FINAL --> DRAFT["gh release create --draft"]
  DRAFT -->|"人工验证后"| PUB["发布正式版"]
```

- 入口：`.github/workflows/release.yml`（**仅手动触发**）或本地 `scripts/release_local.sh`（Actions 额度不足时的默认路径）。
- `package_release.py --finalize` 检查所有平台 manifest 的版本和 commit 一致、二进制哈希与 manifest 一致，并拒绝目录里残留的旧文件——防止“混入了上一次构建的某个文件”。
- 先创建 **draft** Release，验证安装与功能后再发布，草稿对普通用户不可见。
- 发布记录和对账保存在 `docs/*/06-ops/`（如 `image-mcp-release/06-ops/reconciliation.md`）。

**为什么只发 Apple Silicon？** 2026-12-11 用户决定只支持 macOS Apple Silicon，并且 Actions 免费额度用完。多平台矩阵（Intel Mac、Linux、Windows）的源码和脚本仍保留（`install.ps1`、Windows 进程清理代码），恢复发布只需重新加入矩阵。

## 4. 版本与目标平台的编译期常量

`apps/mako/build.rs` 把 Cargo 的 `TARGET` 写成环境变量 `MAKO_TARGET`，`update.rs` 用 `env!("MAKO_TARGET")` 读取。于是每个二进制**在编译时就知道自己是哪个平台**，更新时下载 `mako-<TARGET>.bin`，不可能装错架构。版本号同理来自 `CARGO_PKG_VERSION`，整个 workspace 共享 `[workspace.package] version`。

## 5. 自更新：`mako update`

位置：`apps/mako/src/update.rs`

```text
Updater::new(API = https://api.github.com, token())
release(version)            GET /repos/BiuBiuHu/mako/releases/{latest | tags/vX.Y.Z}
  拒绝 draft / prerelease；tag 必须是 X.Y.Z 正式版本；指定版本时必须完全一致
比较版本：新 ≤ 当前 且没有 --force → 不更新（回滚必须显式 --force）
verified_binary：
  下载 SHA256SUMS（≤ 100 KB），找到恰好一行 “hash  mako-<TARGET>.bin”
  下载二进制（≤ 100 MB），长度必须等于 Release 记录的 size
  SHA-256 必须匹配
write_candidate（临时目录）：
  写入、chmod 755
  macOS：codesign --verify --strict -R=<scripts/mako.requirement>（团队 ID 固定）
         历史无签名版本（0.4.0–0.5.1）只在显式 --force --version 时，按 scripts/legacy-macos.sha256 固定摘要放行
  运行 candidate --version，输出必须恰好是 “mako X.Y.Z”
self_replace(candidate)     原子替换当前可执行文件
```

### 5.1 为什么每一步都要

| 校验 | 防御什么 |
|---|---|
| 只接受正式版本、版本号严格解析 | `../latest` 之类的路径注入；误装预发布版 |
| SHA256SUMS 中**恰好一行**匹配 | 摘要文件被篡改成多行、缺行 |
| 长度等于 Release 记录 | 截断下载 |
| SHA-256 | 传输损坏、CDN 缓存错乱 |
| codesign + 固定 designated requirement | 有人上传了哈希自洽但不是我们签名的二进制（SHA256SUMS 和二进制在同一个 Release 里，能改一个就能改另一个；签名是独立于 GitHub 的信任根） |
| 试运行 `--version` | 二进制能在当前系统上启动（最低系统版本、架构），且版本号就是期望的版本 |
| `self_replace` | 原子替换；Windows 上可替换正在运行的 exe |

**任何失败都发生在替换之前**，旧程序完好无损。测试 `untrusted_candidate_is_never_executed` 确认签名不通过时**不会执行**候选文件（试运行在签名校验之后）。

### 5.2 令牌只发给 GitHub API

- 令牌来源：`GH_TOKEN` → `GITHUB_TOKEN` → `gh auth token`（不保存，每次读取）。
- `Updater::get` 要求请求 URL 与 API 同源，才会附加 `Authorization`。
- 资产下载 URL 是 `api.github.com/.../assets/<id>`，GitHub 会 302 重定向到签名的对象存储地址。`reqwest` 在跨域重定向时自动剥离 `Authorization`，令牌不会发给对象存储。测试 `api_download_checks_hash_size_auth_and_origin` 用本地 HTTP 服务器验证了“非 API 源的 URL 被拒绝”。
- 401/403/404 给出统一提示（私有仓库需要 Contents:read），不回显服务器内容。

## 6. 安装脚本

### 6.1 `install.sh`（macOS）

纯 POSIX shell，只依赖 `curl`、`tar`、`awk`、`sha256sum/shasum`、系统 `codesign`：

1. 校验版本格式、平台（`uname` 必须是 `Darwin/arm64`，Rosetta 下的 x86 终端会被拒绝）。
2. 安装目录默认 `~/.local/bin`；目标是符号链接则拒绝（防止通过链接覆盖别处的文件）。
3. 在**安装目录内**创建临时目录（`mktemp -d`），`trap` 保证退出时清理。同目录保证最后的 `mv` 是原子 rename。
4. 先匿名下载；失败且有 `gh` 时用 `gh release download`（私有仓库）。
5. SHA-256 核对、`codesign` 核对（历史无签名版本使用脚本内写死的摘要）。
6. 试运行 `--version`，通过后才替换。

### 6.2 `install.ps1`（Windows，保留未发布）

逻辑相同：只允许 x64（不在 ARM/32 位 Windows 上静默装 x64）、拒绝链接目标、同目录暂存、可选把安装目录加入用户 PATH。

### 6.3 兼容旧名

环境变量同时识别 `MAKO_*` 和旧的 `HAN_AGENT_*`；凭证库服务名沿用 `han-agent.api-key`；会话和偏好读取兼容 `.han-agent/`。改名不应让老用户的配置失效。

## 7. 本地入口 `./mako`

仓库根目录的 `./mako` 只是 `exec dist/mako`，**不会**触发 Cargo 构建；`scripts/build.sh` 负责构建并原子替换 `dist/mako`。这样日常使用不会因为一次误触而开始几分钟的编译，构建和运行是两个显式动作。

## 8. 关键设计决策

| 决策 | 原因 | 放弃的方案 |
|---|---|---|
| 单个静态二进制 | 安装 = 复制一个文件；无运行时依赖 | 通过 cargo install 分发：用户需要 Rust 工具链 |
| GitHub Releases | 免费、与源码同处、有 API | Homebrew tap：多一个仓库要维护；自建 CDN：成本 |
| 签名作为独立信任根 | Release 被篡改时哈希也能被同时篡改 | 只校验哈希 |
| 试运行后再替换 | 拦截“能下载但不能运行”的包 | 直接替换后再检查：失败时已经坏了 |
| 回滚需要 `--force` | 防止误降级 | 允许任意版本：误操作风险 |
| 手动触发 CI 发布 | Actions 额度有限，且发布需要人工确认 | push tag 自动发布 |

## 9. 边界与已知限制

- 只发布 macOS Apple Silicon。
- 没有自动检查更新提示；需要用户运行 `mako update --check`。
- 没有增量更新，每次下载完整二进制。
- 历史 0.4.0–0.5.1 版本没有 Developer ID 签名，只能通过固定摘要安装。

## 10. 测试

- `apps/mako/src/update.rs`：`pins_and_checksums_are_strict`、`api_download_checks_hash_size_auth_and_origin`、`untrusted_candidate_is_never_executed`（仅在 macOS 上编译运行：用一个会留下标记文件的假程序，验证签名不通过时它从未被执行）
- `scripts/test_distribution.py`：无 Rust 环境下用本地假 Release 验证安装脚本
- `scripts/test_install_windows.ps1`、`scripts/test_notarization.py`、`scripts/verify_release.py`
- `.github/workflows/verify-release.yml`：对已发布版本做下载与安装验证

## 11. 延伸阅读

- [installation.md](../../installation.md)：用户安装说明
- [macos-signing.md](../../macos-signing.md)：签名与公证操作
- 同目录 `implementation-plan.md`、`code-review.md`；`../06-ops/release-plan.md`
