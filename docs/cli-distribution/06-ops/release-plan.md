# Mako 0.4.0 发布方案

当前交付：CLI v0.4.0 与公开官网均已发布，官网支持匿名终端安装与压缩包下载。正式版本、使用边界与真实验证见本文末尾；发布记录通过 PR #14 归并，最终主干/工作树映射留存 work/release-final-reconciliation.json。

## 当前范围（2026-12-11）

用户要求仅支持 macOS Apple Silicon，并说明 GitHub Actions 免费额度已用完。本方案替代 2026-12-10 的五平台云端构建方案；历史测试报告仅保留为当时的证据，不代表当前支持范围。

唯一发行目标为 `aarch64-apple-darwin`，macOS 11+，命令为 `mako`。Intel Mac、Linux、Windows 和 GUI 暂不发布。保留平台源码供未来使用，不继续提供这些平台的构建、安装或更新承诺。

仓库保持 BiuBiuHu/codingAgent 的既有权限；不修改仓库可见性、付费设置、系统凭证权限，也不购买签名服务。所有 Actions 工作流仅手动触发，push / PR 不自动运行。手动工作流仍使用 GitHub runner；额度不足时不触发它们。本地构建为默认发布路径。

## 本次主干归并授权与范围

2026-12-11 用户“好，咱们准备发布到主干吧”：批准将 codex/cli-distribution 中已整合的 0.4.0 功能、会话/模型/等待动画修复，以及 Apple Silicon 本地发行方案提交并归并 main。Code PR #4：<https://github.com/BiuBiuHu/codingAgent/pull/4>；归并前远端 main 为 5c0c991e0baf5603fa3e1e2146a998b39610a339。候选包含 SDK、Runtime、TUI 与 CLI 的同仓库变更，无其他服务仓库、数据库迁移或站点部署。GUI/Web/移动端没有本次交付实体；模型服务无部署变更。

主干归并与安装包对外发布分开核销。本轮以本地 workspace/PTY/安装 fixture 和 Code PR 自审完成归并准备，不触发云端检查；正式 Release 和生产网络下载/更新待下一步。无关的三个未跟踪 HTML 文件留在原工作区，不纳入提交。

0.4.0 延续此前新增完整分发/Runtime 能力的 MINOR 方案；尚未将本轮本地测试产物公开为正式版本，不为重建连续增加 PATCH。发布前仍需核对远端同版本是否被占用。

## 本地构建与验收

1. 整理待发版代码，更新 Cargo workspace/path version、Cargo.lock 与发布说明。提交并合入 main；在干净的 Apple Silicon Mac checkout 上冻结 40 位源码 SHA。不要把无关 HTML、用户工作文件纳入候选。
2. 安装 Rust 1.85+（原生 aarch64 工具链）与 Python 3，执行：

```sh
./scripts/release_local.sh
```

脚本校验平台与干净工作树，设置 `MACOSX_DEPLOYMENT_TARGET=11.0`，运行 fmt、Clippy、workspace 测试、release 构建、无 Cargo PATH 安装验收，验证版本、manifest 与摘要。验证失败不生成正式输出目录；同一输出目录禁止覆盖。脚本不调用模型、不上传、不创建 tag 或 Release。

输出 `dist/release-0.4.0/` 共五个文件：

- `mako-0.4.0-aarch64-apple-darwin.tar.gz`：程序、LICENSE、README。
- `mako-aarch64-apple-darwin.bin`：安装和更新使用的独立程序。
- `install.sh`：固定目标版本的安装脚本。
- `release-manifest.json`：源码 SHA、版本、平台、摘要和大小。
- `SHA256SUMS`：覆盖其余四个文件。

3. 对同一候选执行 TUI 验收，使用本地 fixture，不调用付费模型：

```sh
python3 -m venv work/qa-venv
work/qa-venv/bin/pip install pyte==0.8.2 wcwidth==0.9.6
work/qa-venv/bin/python scripts/acceptance_launch.py --binary dist/mako
work/qa-venv/bin/python scripts/acceptance_approvals.py --binary dist/mako
work/qa-venv/bin/python scripts/acceptance_workbench.py --binary dist/mako
```

4. 记录命令退出码、候选源码 SHA、产物摘要与测试报告。工作树含未提交修改时，先完成提交；本地开发产物不得宣称为精确提交的正式候选。

## 上传与正式发布

先确保冻结提交已推送至远端 main、版本/tag 没有被占用。上传同一批本地产物到 GitHub Release 草稿，无需启动 Actions。版本号与 `--target` 必须来自候选 manifest；以下以 0.4.0 为例：

```sh
release_commit=$(python3 -c 'import json; print(json.load(open("dist/release-0.4.0/release-manifest.json"))["source_commit"])')
gh release create v0.4.0 --repo BiuBiuHu/codingAgent \
  --target "$release_commit" --draft --title 'Mako 0.4.0' \
  --notes-file docs/cli-distribution/06-ops/release-notes.md \
  dist/release-0.4.0/*
```

从草稿下载全部五个文件，核对 manifest、源码 SHA、SHA256SUMS，并在隔离安装目录启动程序。验收同一草稿通过后正式发布；不重建或替换已经验证的资产。

正式发布后，以有仓库访问权限的用户验证安装入口、`mako --version`、`mako update --check` 和 `mako update --version 0.4.0 --force`，确认安装字节与发布摘要一致。正式网络安装仍需实际验收；本地 fixture 成功不代替正式发布证据。回填证据后归位主干。

## 回滚与失败处理

草稿失败时保持未公开状态。正式已公开资产不覆盖、不移动 tag；出现严重问题时停止推广并发布修复版本。已支持的旧版本可通过固定版本安装或 `update --version 旧版 --force` 回滚。安装/更新失败保留旧程序；不删除会话、模型偏好或系统凭证。

## 本地主干候选打包验证

已从干净 worktree 的 7bda7b349283334accc382d1ad9a75320ac3d706 完整执行 scripts/release_local.sh，通过静态检查、125 项测试、release 构建、无 Cargo 安装与五资产 manifest/摘要核验。日志：work/main-readiness-local-release.log；预览包归档：dist/main-ready-preview-7bda7b3。此包仅验证本地发版链路，未上传；正式发版需从归并后的 main 精确提交重新生成。

## 主干归并时状态（历史）

本次为范围和构建路径调整；没有在本次修改中上传、触发云端构建或发布正式版本。发布候选 SHA、草稿下载、正式网络安装与观察证据待实际发版回填。


## 正式发布执行（2026-12-11）

授权来源：用户“可以，继续推进，然后写一个moka的官网发出来”，沿用已确认的 Mako 品牌与 Apple Silicon 范围，授权本次安装包正式发布及官网建设上线；用户随后确认沿用 Mako，并允许公开下载编译好的安装包；代码仓库继续私有。无付费 runner、域名购买、仓库公开或系统凭证迁移。

冻结 CLI 源码：main / 2ab1f7f12b64826842e5b3bad27bed6ded5b3ee7，版本 0.4.0，target aarch64-apple-darwin。Code PR #4 已合并，主干树与已验证候选一致。已核对远端不存在 Release 和 v0.4.0 tag，禁止覆盖已发布资产。

| 系统 | 决策与来源 | 验证与发布路径 |
|---|---|---|
| CLI / SDK / Runtime / TUI | 发布，同仓库上述 main SHA | 干净本机打包、草稿安装、发布后实际安装与原生更新 |
| 官网 | 新建 Sites 独立源码仓库，ID appgprj_6b1b4bd35f3081919076c99d546de183 | 本地功能/响应式验收后，保存提交并发布；源码 SHA、版本、URL 待回填 |
| 模型服务/认证/DB | 不发布，无服务端、数据库或身份配置变更 | 全部验收使用 loopback fixture，不调用付费模型 |
| GUI/Web 应用/移动 App | 不发布，无这些交付实体 | 官网仅介绍和下载页，不宣称桌面 GUI 已实现 |

CLI 先从同一草稿验收并发布，再使官网指向已发布的同版本产物。官网与 CLI 同为 0.4.0；公开下载若获准，仅分发与 Release 摘要一致的二进制/压缩包，源码仓库继续私有。正式发布后验证固定 URL、安装/更新、字节摘要和至少两分钟观察窗口。部署记录、检查报告和清理证据持续回填本 Release PR。

状态：approved（用户确认正式发布、官网上线与公开二进制下载）；CLI candidate-frozen，草稿验收通过；官网已冻结并完成私有预览。

正式执行前证据：

- CLI 从干净 main / 2ab1f7f12b64826842e5b3bad27bed6ded5b3ee7 完整运行 release_local.sh，通过 fmt、Clippy、125 项测试、构建与安装；日志 work/release-0.4.0-main-build.log。
- GitHub 草稿 v0.4.0 五个资产全部真实下载，manifest/源码/摘要核验通过；隔离 PATH 无 Cargo、真实安装和安装字节核验通过。实际草稿程序的启动/审批/工作台 PTY 通过，日志 work/release-0.4.0-draft-*.log。
- Sites 源码 da1588b86c5a401c7d0682455dfba9091110c6f6，保存版本 appgprj_6b1b4bd35f3081919076c99d546de183~appgver_5799867a48f48191bcedec597ddb90cc；私有预览 deployment appgdep_6b1b4dfde56c8191b882cf35e834b2f8 成功，固定入口 https://mako-code.cgj9m4xyjr.chatgpt.site。此阶段仅 owner 可见，公开切换仍待 CLI 正式发布后执行。
- 官网本地 HTTP 验收：桌面 1440、移动 390 无横向溢出；示例切换、键盘 tab 逻辑、复制命令、FAQ、锚点与所有资源/下载链接 200；源码/构建归档 work/mako-website-deploy.tar，移动安装页截图 work/mako-site-mobile-install-final.png。
- 官网上公开的五个资产与已验收草稿字节完全一致，不暴露模型凭证或私有源码。网站仅静态资源，无 API/DB/第三方回调，无新增客户端应用。


## 正式部署与线上核销（2026-12-11）

- CLI：GitHub 正式 v0.4.0，publishedAt 2026-12-11T01:13:26Z，targetCommitish/tag 均为 main 的 2ab1f7f12b64826842e5b3bad27bed6ded5b3ee7；五资产与草稿一致。已真实安装、--check、--force 原生重装并复核字节。首次网络超时已重试通过，不修改正式资产。
- 官网：公开 https://mako-code.cgj9m4xyjr.chatgpt.site；Sites project appgprj_6b1b4bd35f3081919076c99d546de183，源码 905b3f78ca03307c48303617b2976265b2fc7990，version appgprj_6b1b4bd35f3081919076c99d546de183~appgver_e764ca1e6a788191b884977cf31f7a57，deployment appgdep_6b1b522214508191ba96cf6473396832。首次 owner-private 预览后切公开，等待权限传播后匿名首页与全部资产返回 200；无 bypass token。
- 对外路径：官网实际浏览器下载压缩包、摘要比对、解压运行 --version 成功；官网无 GitHub 登录要求。GitHub 安装器/updater 保留私有仓库权限，FAQ 与安装文档明确区分。
- 发布矩阵：CLI/SDK/Runtime/TUI 已发布；静态官网已发布；模型/身份/数据库无部署变更；没有遗漏独立 GUI、Web 客户端或移动 App 产物。
- 正式源码已进入远端主干；Sites 源码经 helper commit/push 保存，未从未提交工作区部署。Release PR #14 只回填安装、官网与核销文档。下一步完成观察窗口、访问策略/版本漂移核对、归并本 PR 与工作树清理。


## 最终观察与归位（2026-12-11）

公开部署 01:20:36 UTC 后，于 01:25:53 UTC 再次主动核验（超过两分钟）：首页 canonical 指向本官网、版本说明/CSS/JS/sitemap/manifest/SHA256SUMS 均匿名 200；tag/targetCommitish/版本/五资产摘要无漂移。实际浏览器下载字节核验通过；随后精确 tar 解压运行因浏览器 quarantine 标记等待系统确认，已停止该子进程，不将其计为启动通过。新增官网终端安装脚本，使用 HTTPS 下载同一 SHA 校验程序，实际安装、启动与正式摘要核验通过；未修改系统安全设置。静态站近十分钟错误日志为空；结论同时依据主动页面/下载/安装探针，不以空日志替代链路验证。

Sites audience 最终 public、站点版本 3；源提交 905b3f78ca03307c48303617b2976265b2fc7990 保存在绑定源码仓库，工作树干净。原 Rust 仓库保持 private，CI 全部手动，无自动 Actions 运行。模型凭证/用户数据/DB 无修改。

本次 detached 构建 worktree 的已发布资产归档至主工作区 dist/release-0.4.0，摘要核验后已移除构建 worktree。Release 记录 worktree 在 PR #14 合并并确认祖先关系后移除；全部日志/下载/截图留在主工作区 work/，官网独立源码目录保留用于维护。主工作区的三个原始 HTML 文件保持不变；其它需求分支不清理。回滚点为 GitHub v0.4.0 与 Sites 版本记录，正式二进制保持不可变。

核销结论：CLI 与官网均正式发布并完成实际验证；Release PR #14 归并后，主工作区同步 main，核对并记录最终 merge SHA、worktree 清单与公开入口状态，即完成本次发布。归位结果保存在主工作区 work/release-final-reconciliation.json。


### 官网安装路径补充

精确的浏览器下载 → tar 解压测试发现 quarantine 标记触发 macOS 手动确认；该项没有记为自动启动通过，也未移除隔离标记或修改系统安全设置。官网新增 install-mako.sh 一键终端安装入口，使用 HTTPS 下载原始正式二进制与 SHA256SUMS，校验版本/摘要后原子安装，默认 ~/.local/bin。无 Rust/Cargo/Python/GitHub 登录要求。

官网终端脚本已通过原安装器的失败/重复摘要/重复安装/非支持平台/链接/PATH 幂等回归，实际匿名 HTTPS 安装与 --version、正式安装字节核验通过。该调整只影响静态官网与独立网站安装器，不改写已发布的五个 CLI 资产。网站最终源码 905b3f78ca03307c48303617b2976265b2fc7990，版本 3，deployment appgdep_6b1b522214508191ba96cf6473396832。


最终官网源码 905b3f78ca03307c48303617b2976265b2fc7990 的匿名首页、官网安装器、正式 manifest 与 SHA256SUMS 再次核验通过，命令复制完成状态与 390px 布局通过；证据 work/release-observation.json、work/mako-site-final-install-mobile.png。初始网络超时与 macOS 浏览器隔离确认均按真实结果记录，没有将未完成的子进程计为成功。官网推荐路径已通过匿名下载脚本 → 真实安装 → 程序启动 → 正式字节核验全链路。
