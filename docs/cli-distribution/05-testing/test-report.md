# 分发测试报告

## 正式 0.4.0 与官网验收（2026-12-11）

CLI 来自 main / 2ab1f7f12b64826842e5b3bad27bed6ded5b3ee7，tag v0.4.0；正式发布于北京时间 09:13:26。官网固定入口 https://mako-code.cgj9m4xyjr.chatgpt.site，源码 905b3f78ca03307c48303617b2976265b2fc7990，保存版本 appgprj_6b1b4bd35f3081919076c99d546de183~appgver_e764ca1e6a788191b884977cf31f7a57，公开部署 appgdep_6b1b522214508191ba96cf6473396832。

| 正式路径 | 结果与证据 |
|---|---|
| 主干冻结构建 | fmt、Clippy、125 测试、release/安装通过；work/release-0.4.0-main-build.log |
| 草稿全资产下载/安装/启动 | 五资产摘要与源码、无 Cargo PATH 安装、启动/审批/工作台 PTY 通过；work/release-0.4.0-draft-*.log |
| 正式 Release | tag/targetCommitish 精确映射主干，五资产正式下载与 manifest 核验通过；work/release-published-0.4.0 |
| 正式原生 update | --check、--version 0.4.0 --force 成功，安装字节与正式 SHA 一致；work/release-0.4.0-update-retry.log |
| 官网匿名访问/下载 | 首页与五资产无需登录，下载字节与正式 Release 完全相同；work/site-public-verification.json |
| 浏览器下载与终端安装 | 浏览器下载同名 tar.gz 并核对摘要；官网终端脚本安装后 --version 返回 mako 0.4.0，安装程序与正式摘要一致；work/mako-browser-download.tar.gz |
| 官网功能与响应式 | 1440/390 页面无横向溢出；示例切换、安装命令复制、FAQ、锚点、静态链接正常；work/mako-site-live-mobile.png、mako-site-mobile-install-final.png |

官网安装器回归：install-mako.sh 的本地运输 fixture 覆盖原安装器边界用例并全部通过；从正式官网实际下载脚本、安装到隔离目录、--version 及安装字节核验通过，测试路径 work/site-official-installer。浏览器下载程序的 quarantine 确认属于手动路径；首轮 Python 解包复制的启动通过不替代这一步，本轮已明确区分，不把阻塞的 tar 进程计为通过。

故障与复验：第一次强制更新因连接 GitHub 超时失败，重试同一正式资产后成功且安装摘要不变；无需修补或替换已发布二进制。Sites 公开权限初次传播期间匿名请求仍为 401，随后实际首页、浏览器和全部资产均恢复 200，未使用任何 bypass token，也未关闭私有代码仓库权限。

本次只在原生 Apple Silicon Mac 验收，不声称已在 macOS 11 真机验证；二进制 Mach-O 最低版本为 11.0。暂无 Developer ID 签名/公证，页面明确说明。真实付费模型未调用。官网无后端/DB/外部回调；使用匿名探针与实际浏览器下载代替健康页自测。

公开部署超过两分钟后复查匿名页面/资产、canonical、tag、源码与摘要无漂移；官网终端安装脚本的真实下载、安装与启动通过；浏览器 quarantine 的手动确认路径明确标注，未自动解除系统隔离，Sites 近十分钟错误日志为空。证据 work/release-observation.json。发布记录 PR #14 待主干同步与临时 worktree 清理后核销。此前本地候选/五平台报告保留为历史。

## 当前主干候选验证（2026-12-11）

本次目标为合入 main，Code PR #4：<https://github.com/BiuBiuHu/codingAgent/pull/4>。当前发行范围仅 macOS Apple Silicon；下文五平台记录保留为历史，不再作为当前门禁。测试使用本机原生 aarch64 工具链、release 二进制、临时目录和 loopback 模型 fixture，不调用付费模型。

| 检查 | 结果 | 本地证据 |
|---|---|---|
| cargo fmt --all --check | 通过 | 命令退出码 0 |
| cargo clippy --workspace --locked --all-targets -- -D warnings | 通过 | work/main-readiness-clippy.log |
| cargo test --workspace --locked | 125 passed，0 failed，1 ignored | work/main-readiness-tests.log |
| ./scripts/build.sh | release 构建通过 | work/main-readiness-build.log |
| CLI 无 TUI feature / 独立 Runtime 检查 | 通过 | work/main-readiness-headless.log、main-readiness-runtime.log |
| scripts/test_distribution.py --binary dist/mako | 安装、故障保留旧程序、非支持平台拒绝通过 | work/main-readiness-install.log |
| acceptance_launch.py | 默认新会话、保留模型、显式恢复和历史保留通过 | work/main-readiness-launch.log |
| acceptance_approvals.py / acceptance_workbench.py | 审批、真实工具、子代理、长列表模型切换与冷启动通过 | work/main-readiness-approvals.log、main-readiness-workbench.log |
| acceptance_planning.py / acceptance_init.py | 计划只读、批准执行、指令初始化通过 | work/main-readiness-planning.log、main-readiness-init.log |
| acceptance_steering.py / acceptance_context.py | 运行中插话、等待动画、上下文占用通过 | work/main-readiness-steering.log、main-readiness-context.log |
| smoke_real_model.py --self-test | 7 个本地自测场景通过 | work/main-readiness-smoke.log |
| YAML / shell / Python / diff 检查 | 四个 workflow 仅 workflow_dispatch；语法与 diff 通过 | 本地检查退出码 0 |

唯一 ignored 为显式创建/删除原生 Keychain fixture 的既有单测，本次未主动操作用户凭证。无真实厂商 API 验证；模型列表维护来源和适用范围见 README。用户的 cuda-intro.html、mako-intro.html、qwen-intro.html 不纳入候选。

状态：本地主干归并验收通过；GitHub Actions 不触发。完整本地发版脚本已在干净 worktree 的 7bda7b349283334accc382d1ad9a75320ac3d706 上通过，生成并验证五个资产，日志为 work/main-readiness-local-release.log；正式 Release、实际网络安装与更新仍属后续发布步骤，不因合入主干标记完成。

## 版本历史
v1 · 2026-12-10 · 本地测试记录；CI/正式下载待回填。

## 当前决策
以下为 2026-12-10 历史记录；当前门禁以本文首节与当前发布方案为准。

本地 cargo test --workspace --locked：69 passed、1 ignored（既有 macOS 原生凭证测试）。fmt 与 Clippy -D warnings 通过。updater 真实 loopback HTTP 验证授权头、损坏/缺包/非法来源/401、404 处理与令牌脱敏；安装器将使用实际 release 二进制和隔离 HOME/PATH，故障时对比旧文件字节。完整五平台/安装/升级/PTY/线上探针结果待后续更新。

## v2 Mako 改名与兼容回归
2026-12-10：本地 workspace 71 passed、1 ignored；fmt/Clippy/headless/release 构建通过。新增旧偏好/旧会话路径只读迁移与旧 skills 加载、Mako 优先级回归。Mako 实际二进制安装（不带 Cargo 的 PATH）、默认 TUI 启动、交互审批、工作台完整 fixture/PTY 通过。上一轮 commit 1ca88f1 的四个 Unix 平台全部通过；Windows Rust/Job Object 测试通过但安装 fixture 失败（作用域遮蔽），已修正，等待当前 Mako 五平台 CI，不用旧品牌的成功替代本候选验证。

## Windows PowerShell 5.1 真实回归失败与修复
Mako 候选 81a9917 的 Windows 初装通过、重复安装失败：.NET Framework File.Replace 第三个空参数被 PowerShell 绑定为空字符串，出现 The path is not of a legal form。改用临时备份路径，旧文件在原子替换成功后随临时目录清理，等待最终候选复验。四个平台 Unix 全部通过不替代 Windows 门禁。
