# Mako 0.9.0 测试与发布

## 冻结候选

源提交 dba04ee10a1827d60a6c83fdd6807a1ae9883796，官网提交 827cb8ca66325cc4629743c6f7c16417cb70a2aa。正式程序支持 macOS 11+ 的 Apple Silicon Mac。日志在主工作区 work/release-0.9.0。

- 格式检查、Clippy 和254 项 Rust 测试通过。默认跳过三项外部环境测试，其中两项官方 MCP 服务测试独立运行通过，使用 filesystem 和 Python SDK 2.3.0 的 stdio 与 Streamable HTTP。钥匙串另用签名程序冷启动验证。见 final-build.log、real-final.log 和 pty-tui.log。
- Developer ID 签名通过，Apple 公证 Accepted，任务 e08e72ac-767d-4af5-b55b-c9fa71ffe5c4。程序 SHA-256 为 c165b611ea2252ccc1e5a2b2c01e72717b174d46dca7cd2373c82a5fb0cb57b3。
- 22 组终端验收通过，覆盖联网、缓存命中率、滚轮和长输出，以及目标的设置、预算、暂停和恢复，团队并行、审批队列和文件占用，Code Mode 批量调用与 MCP 集成，以及图片拖入、模拟剪贴板、附件移除、非视觉模型拒绝、图片历史恢复、工作区查看图片、附图后连续调用两台服务器、审批和新会话信任重置。另测启动、权限、上下文、折叠、恢复、工作区、计划、插话、项目初始化、思考流、暂停续跑和凭证读取。使用本地模型模拟服务。见 pty-*.log。
- 五个草稿文件与构建输出逐字节一致，独立安装以及团队、目标、Code Mode、图片、MCP、会话、启动、暂停续跑均通过。见 draft*.log。
- 官网预览用浏览器验证 320、390、820 和 1440 像素宽度下的首页、八个版本、详情、30 篇文章、复盘筛选与文章正文。安装脚本语法通过。见 site-preview.log。
