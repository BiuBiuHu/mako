# Mako 0.7.0 测试与发布

## 冻结候选

源提交 60154aa5ce24d528af77cb2ff66148909eb0a1d2，官网提交 491bd62aaed0e712c9de527aaa8ec7806200ca87。正式程序支持 macOS 11+ 的 Apple Silicon Mac。日志在主工作区 work/release-0.7.0。

- 格式检查、Clippy 和 180 项 Rust 测试通过。默认跳过三项外部环境测试，其中两项官方 MCP 服务测试独立运行通过，使用 filesystem 和 Python SDK 2.3.0 的 stdio 与 Streamable HTTP。钥匙串另用签名程序冷启动验证。见 build.log、real-final.log 和 pty-tui.log。
- Developer ID 签名通过，Apple 公证 Accepted，任务 4fadbb7e-c284-476f-b921-a05dc3a680fb。程序 SHA-256 为 aa644a5e761a990653fe2b2c83aeb682676431105f82f43362775c719ad8a51c。
- 15 组终端验收通过，覆盖图片拖入、模拟剪贴板、附件移除、非视觉模型拒绝、图片历史恢复、工作区查看图片、附图后连续调用两台服务器、审批和新会话信任重置。另测启动、权限、上下文、折叠、恢复、工作区、计划、插话、项目初始化、思考流、暂停续跑和凭证读取。使用本地模型模拟服务。见 pty-*.log。
- 五个草稿文件与构建输出逐字节一致，独立安装以及图片、MCP、会话、启动、暂停续跑均通过。见 draft*.log。
- 官网预览用浏览器验证 320、390、820 和 1440 像素宽度下的首页、六个版本、详情与版本定位。安装脚本语法通过。见 site-preview.log。

## 生产验证

[正式版本](https://github.com/BiuBiuHu/mako/releases/tag/v0.7.0) 于 2026-12-13T08:59:00Z 公开。标签指向冻结候选，五个文件均与草稿和构建副本一致。压缩包解压启动、0.6.0 原版升级、0.7.0 指定版本重装和官网脚本独立安装的程序均与 Apple 公证回执的 SHA-256 一致。再次运行 codesign --check-notarization 通过。

公开包验证了图片多模态、两台 MCP 服务器连续工具调用、会话切换后项目服务器信任重置、新建会话后立即输入、授权隔离、F5、恢复会话、撤销、启动、审批、工作区、暂停续跑、折叠和思考流。证据见 public-*.log、update.log、website-install.log 和 notarization-verified.log。运行日志来自真实客户端和本地模型测试，不涉及线上模型或数据库。

[官网](https://biubiuhu.github.io/mako/) 构建后 156 秒复核了首页、更新日志、样式、下载说明、安装脚本、全部五个文件、最新发布、标签及升级查询，均与冻结版本一致。结果见 ../06-ops/observation.json。浏览器复验和隔离回退测试首次出现网络超时，重试后四档宽度的在线页面以及 0.7.0 回退到 0.6.0 再升级均通过。见 web-live.log 和 rollback.log。未在另一台全新 Mac 上验证浏览器隔离下载后的首次启动。
