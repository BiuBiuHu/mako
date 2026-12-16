# v0.11.0 代码核对
七个原分支通过 merge-base 验证均包含在候选中，#58 保留合并历史归入主干。
解决重叠时保留 Config::resolve 用户配置与 prepare_magpie 刷新目录，使用协议工厂构建供应商，将 User-Agent 放到两种协议共用的 HTTP 层。保留 Hooks 和 prompt_suggestions 字段、帮助命令和多行输入。Anthropic 摘要测试适配新增请求选项。
323 项 Rust 测试、28 组终端验收、两项真实 MCP 集成通过。新增功能覆盖用户配置自动读取、Anthropic 流式思考和工具往返及签名历史、magpie 目录与窗口、Hooks 信任和阻断、建议采用与取消、多行键盘协议退出恢复。
后台进程测试改用 macOS 自带 Perl 调用 setsid(2)，保留 Linux setsid 命令路径。建议验收等待请求在途后验证取消，插话验收等待任务完成再核对空闲界面，未改变对应产品行为。
评测适配器使用伪 Harbor 环境验证接口契约，并通过真实 CLI 和模拟模型验证后台存活。无可用 Docker daemon 与 Harbor，没有重跑全量付费评测，也未声称当前版本取得文章中的分数。
Anthropic 事件格式参照 https://platform.claude.com/docs/en/build-with-claude/streaming 核对。真实账户与真实 magpie 应用未验证，协议和网关验证使用本地模拟服务。
