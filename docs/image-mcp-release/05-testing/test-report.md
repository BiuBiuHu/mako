# Mako 0.7.0 测试与发布

## 冻结候选

源提交 60154aa5ce24d528af77cb2ff66148909eb0a1d2，官网提交 491bd62aaed0e712c9de527aaa8ec7806200ca87。正式程序支持 macOS 11+ 的 Apple Silicon Mac。日志在主工作区 work/release-0.7.0。

- 格式检查、Clippy 和 180 项 Rust 测试通过。默认跳过三项外部环境测试，其中两项官方 MCP 服务测试独立运行通过，使用 filesystem 和 Python SDK 2.3.0 的 stdio 与 Streamable HTTP。钥匙串另用签名程序冷启动验证。见 build.log、real-final.log 和 pty-tui.log。
- Developer ID 签名通过，Apple 公证 Accepted，任务 4fadbb7e-c284-476f-b921-a05dc3a680fb。程序 SHA-256 为 aa644a5e761a990653fe2b2c83aeb682676431105f82f43362775c719ad8a51c。
- 15 组终端验收通过，覆盖图片拖入、模拟剪贴板、附件移除、非视觉模型拒绝、图片历史恢复、工作区查看图片、附图后连续调用两台服务器、审批和新会话信任重置。另测启动、权限、上下文、折叠、恢复、工作区、计划、插话、项目初始化、思考流、暂停续跑和凭证读取。使用本地模型模拟服务。见 pty-*.log。
- 五个草稿文件与构建输出逐字节一致，独立安装以及图片、MCP、会话、启动、暂停续跑均通过。见 draft*.log。
- 官网预览用浏览器验证 320、390、820 和 1440 像素宽度下的首页、六个版本、详情与版本定位。安装脚本语法通过。见 site-preview.log。
