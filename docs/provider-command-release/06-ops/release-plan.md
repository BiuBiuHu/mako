# v0.12.0 正式发布
用户要求拉取最新代码并发布，沿用本会话 GitHub Release、静态官网、Apple 公证和本机更新的正式发布目标。
客户端时间工具确认当前日期 2026-12-30、时区 Asia/Shanghai。上一正式版本 v0.11.0；新增供应商添加命令和文档体系，按新增兼容能力发布 MINOR v0.12.0，无数据迁移。
冻结候选 a537772af4201281f15241a07dd3d76ed1985a82 与主干合并提交 71a24b49ddb74b8c121b976e8d77401b3638f3cf 文件树一致。版本由 #62 合入，功能与文档来自 #60、#61。
官网冻结提交 18ab36f48769cf0831bb21340cf50f7bc1a2522b，入口 https://biubiuhu.github.io/mako/ 。安装包入口 https://github.com/BiuBiuHu/mako/releases/tag/v0.12.0 。
仅发布 macOS 11+ Apple Silicon CLI/SDK/Runtime/TUI 和静态官网，无移动端、GUI、Web 应用、数据库或第三方回调更新。用户原有模型服务和凭据不修改，凭据测试仅创建和删除唯一回环测试条目。
签名和公证通过后，先验证草稿下载、独立安装及新命令原生钥匙串，再公开版本、官网，执行匿名下载、摘要、安装、升级、强制重装、隔离回退、公开包命令验收、实际官网页面和至少 120 秒观察。
回退使用 mako update --version 0.11.0 --force，官网回退至 3025e7b5471a2964361b16bf4ff79bfd07b6d9e2。
独立 clone、日志、测试与产物在 work/release-0.12.0，没有新增 Git worktree。保留原有 jackal/ 和三个未跟踪 HTML，按摘要核验。公开包验证后同步本机 mako 和 ./mako。

候选 a537772af4201281f15241a07dd3d76ed1985a82，官网 18ab36f48769cf0831bb21340cf50f7bc1a2522b。

公开发布、官网上线、下载升级回退及观察完成，见 artifact-evidence.json 和 observation.json。
