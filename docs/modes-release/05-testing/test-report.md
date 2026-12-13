# Mako 0.8.0 测试与发布

## 冻结候选

源提交 9ce0bb3911f9fd8db4375a708bd2adad58c15e7d，官网提交 3e289f160365f2aad9a80448fc76b5d9549e53c6。正式程序支持 macOS 11+ 的 Apple Silicon Mac。日志在主工作区 work/release-0.8.0。

- 格式检查、Clippy 和 208 项 Rust 测试通过。默认跳过三项外部环境测试，其中两项官方 MCP 服务测试独立运行通过，使用 filesystem 和 Python SDK 2.3.0 的 stdio 与 Streamable HTTP。钥匙串另用签名程序冷启动验证。见 build.log、real-final.log 和 pty-tui.log。
- Developer ID 签名通过，Apple 公证 Accepted，任务 de687613-c111-40fd-8931-6ce402f6e0df。程序 SHA-256 为 c17d44b392641e8052b5af96a0e914967917b520b5afb2cc41e7a1052a51754c。
- 18 组终端验收通过，覆盖目标的设置、预算、暂停和恢复，团队并行、审批队列和文件占用，Code Mode 批量调用与 MCP 集成，以及图片拖入、模拟剪贴板、附件移除、非视觉模型拒绝、图片历史恢复、工作区查看图片、附图后连续调用两台服务器、审批和新会话信任重置。另测启动、权限、上下文、折叠、恢复、工作区、计划、插话、项目初始化、思考流、暂停续跑和凭证读取。使用本地模型模拟服务。见 pty-*.log。
- 五个草稿文件与构建输出逐字节一致，独立安装以及团队、目标、Code Mode、图片、MCP、会话、启动、暂停续跑均通过。见 draft*.log。
- 官网预览用浏览器验证 320、390、820 和 1440 像素宽度下的首页、七个版本、详情与版本定位。安装脚本语法通过。见 site-preview.log。

## 生产验证

[正式版本](https://github.com/BiuBiuHu/mako/releases/tag/v0.8.0) 于 2026-12-13T16:55:43Z 公开。标签指向冻结候选。刚公开时部分下载短暂返回 404，重试后五个文件均与草稿和构建副本一致。压缩包解压启动、0.7.0 原版升级、0.8.0 指定版本重装和官网脚本独立安装的程序均与 Apple 公证回执的 SHA-256 一致。再次运行 codesign --check-notarization 通过。

公开包验证了目标、团队、Code Mode、图片多模态、两台 MCP 服务器连续工具调用、会话切换后项目服务器信任重置、新建会话后立即输入、授权隔离、F5、恢复会话、撤销、启动、审批、工作区、暂停续跑、折叠和思考流。证据见 public-*.log、update.log、website-install.log 和 notarization-verified.log。运行日志来自真实客户端和本地模型测试，不涉及线上模型或数据库。

[官网](https://biubiuhu.github.io/mako/) 构建后 513 秒复核了首页、更新日志、样式、下载说明、安装脚本、全部五个文件、最新发布、标签及升级查询，均与冻结版本一致。结果见 ../06-ops/observation.json。四档宽度的在线页面验证通过。隔离回退测试首次下载旧版超时，重试后已从 0.8.0 回退到 0.7.0 并再次升级。见 web-live.log 和 rollback.log。未在另一台全新 Mac 上验证浏览器隔离下载后的首次启动。
