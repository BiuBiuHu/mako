# v0.10.0 正式发布
用户于 2026-12-16 要求拉取最新代码、测试 Token Plan 分支、合并主干并发布新版本。沿用 GitHub Release、静态官网和正式版本 Apple 公证的既有发布授权。
上一正式版 v0.9.1。新增兼容的订阅接入能力，按版本规则提升 MINOR 至 v0.10.0，无数据迁移或既有配置破坏。首次口头计划的 v0.9.2 已在冻结前更正。
冻结候选 4e15282b949315ec357c251d3c944bbdaf1854c6 与主干合并提交 0626e889a6a53b3c45a0b462d99e93d648607008 文件树一致。源码由 #49 合入。
官网冻结提交 069abe7854700c913d3c098d6eab615c74079afb，正式入口 https://biubiuhu.github.io/mako/ 。安装包入口 https://github.com/BiuBiuHu/mako/releases/tag/v0.10.0 。
仅发布 macOS 11+ Apple Silicon CLI/SDK/Runtime/TUI 与静态官网。无 Web 应用、移动端、GUI、数据库或回调部署。订阅服务由外部供应商维护，本次不修改用户账户或凭据。
先验证签名公证包、草稿独立安装及功能，再公开版本和官网。执行匿名下载校验、升级、重装、隔离回退、生产下载包终端回归、官网实际浏览器验证和至少 120 秒观察。未配置订阅 Key，真实账户验证不适用现有发布环境，明确记为未执行。
回退至 v0.9.1，命令 mako update --version 0.9.1 --force，官网回退提交 b99cf4c16c31c3b43e522b747ed0bdd4f858a8bc。
使用独立 clone 和 work/release-0.10.0 保存源码、日志、产物，无新建 Git worktree。保留原有 jackal/ 和三个未跟踪 HTML，并核对摘要。公开验证后同步本机 mako 和 ./mako。

候选 4e15282b949315ec357c251d3c944bbdaf1854c6，官网 069abe7854700c913d3c098d6eab615c74079afb。

公开发布、官网上线、下载升级回退及观察完成，见 artifact-evidence.json 和 observation.json。
