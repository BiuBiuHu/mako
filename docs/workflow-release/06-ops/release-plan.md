# v0.11.0 正式发布
用户于 2026-12-17 明确要求七个分支联合测试、合并主干、发布新版本，并将两篇评测复盘放到官网博客。沿用当前 GitHub Release、静态官网和正式版本 Apple 公证的既有授权。
上一正式版本 v0.10.0，新增兼容用户能力，按 MINOR 提升至 v0.11.0。新增用户配置、两种协议、自定义请求头、magpie、Hooks、可选建议、多行输入、长任务和评测工具。
冻结候选 ff49ff41a17d9ee46e567367eb6d678b5749330e 与主干合并提交 5ff8beb4d5f28788cb4410150ebf595cd4e4179f 文件树一致，代码由 #58 合入。
官网冻结提交 3025e7b5471a2964361b16bf4ff79bfd07b6d9e2，入口 https://biubiuhu.github.io/mako/ 。公开版本入口 https://github.com/BiuBiuHu/mako/releases/tag/v0.11.0 。
只发布 macOS 11+ Apple Silicon CLI/SDK/Runtime/TUI 和静态官网。无 GUI、移动端、Web 应用、数据库或回调部署。外部供应商和用户账户不由本次发布更新。
新功能以本地模型和网关模拟服务测试。Hooks 在用户权限下运行命令，项目 Hooks 显式信任后才启用；下一句建议默认关闭，启用后多一次模型请求。
两篇文章保留 2026-12-16 的原评测记录、环境限制与分数口径。本次不重跑全量付费评测，不能将 54/68 当作当前版本的新评测分数。
签名公证、草稿安装和新功能复验通过后，再公开版本与官网，执行匿名下载、摘要、升级、重装、隔离回退、公开包终端回归、实际官网浏览器和至少 120 秒观察。
回退命令 mako update --version 0.10.0 --force；官网回退至 069abe7854700c913d3c098d6eab615c74079afb。测试副作用仅在隔离目录。
独立 clone、日志与产物位于 work/release-0.11.0，没有新增 Git worktree。保留原有 jackal/ 和三个未跟踪 HTML，并核对摘要；公开包验证后同步本机 mako 与 ./mako。

候选 ff49ff41a17d9ee46e567367eb6d678b5749330e，官网 3025e7b5471a2964361b16bf4ff79bfd07b6d9e2。

公开发布、官网上线、下载升级回退及观察完成，见 artifact-evidence.json 和 observation.json。
