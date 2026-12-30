# Mako v0.12.0 测试记录
冻结候选 a537772af4201281f15241a07dd3d76ed1985a82，官网提交 18ab36f48769cf0831bb21340cf50f7bc1a2522b。详细日志在主工作区 work/release-0.12.0。
格式检查、Clippy 和 331 项 Rust 测试通过，默认跳过三项外部环境测试。两项真实 MCP 集成和签名程序钥匙串冷启动独立验证。见 build.log、real-final.log、pty-tui.log。
新 providers add 命令在 macOS 原生钥匙串验证，覆盖隐藏输入、实际保存后由下一次 mako run 读取并调用模拟模型、模型字段更新保留 Key、BOM/CRLF 管道替换 Key、Esc/Ctrl+C 不改配置及终端恢复。凭据使用随机供应商名和随机回环端点，配置保存在临时 MAKO_HOME，退出后只删除对应测试凭据。未改动原用户配置。原脚本中的 Linux D-Bus/gnome-keyring 缺失分支未在 macOS 执行，macOS 原生保存与读取实际通过。见 provider-add-native.log。
另有 10 组终端验收通过，覆盖自定义协议、启动、会话、钥匙串冷启动、Hooks、多行输入、建议、上下文、思考流和暂停恢复，模型使用本地模拟服务。
Developer ID 签名及 Apple 公证 Accepted，任务 0cd8b050-c1b0-4307-b624-0223975b3bbd，SHA-256 为 498dd3fd25435c21bb2864b69bd95ff45306e31cde26f1feaaafaf046ce10286。
五个草稿文件与构建输出一致，独立安装后原生新命令、自定义协议、启动与会话复验通过。
官网四档宽度验证 32 篇文章、七篇复盘、十二个版本和新增命令说明，原博客文件保留，安装脚本语法通过。
未做真实供应商账户调用，也未在另一台全新 Mac 测试浏览器首次下载启动。

补充无 TUI 构建检查 cargo check --locked -p mako --no-default-features 通过，见 headless-check.log。构建、草稿与公开包三个阶段的原生凭据测试均验证清理后条目不存在，分别见 native-cleanup-dist.json、native-cleanup-draft-installed.json、native-cleanup-tar-installed.json。

## 生产验证
正式 GitHub Release 五个文件匿名下载后与草稿、构建输出逐字节一致，摘要与公证回执一致。压缩包解压、v0.11.0 升级、强制重装、官网脚本独立安装均通过。签名和在线公证验证通过。本机 mako 与项目 ./mako 已同步。
公开下载的程序完成供应商添加命令的 macOS 原生钥匙串与终端交互，以及自定义协议、会话、启动和暂停恢复的回归。使用本地模型模拟服务，没有调用付费模型或改动生产数据库。
官网实际发布版本经四种屏宽浏览器检查，32 篇文章、复盘筛选、七篇完整正文、十二个版本和下载说明均通过。原有复盘文章的线上字节与预览一致。至少两分钟观察后复查发布、标签、文件摘要、Pages 来源和更新查询通过。
隔离副本完成 v0.12.0 → v0.11.0 → v0.12.0 回退与升级。
未在另一台全新 Mac 上验证浏览器下载后的首次启动。
详细日志保留在主工作区 work/release-0.12.0。
