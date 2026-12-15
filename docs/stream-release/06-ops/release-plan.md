# Mako v0.9.1 正式发布
用户于 2026-12-16 明确要求测试这个修复、合并主干并发布新版本，沿用现有 GitHub Release 与官网发布目标和正式版本 Apple 公证授权。按补丁版本 v0.9.1 发布。
冻结候选 5e9e1dfd8e609804239ea9c37d9caf53fa33b10c，主干合并提交 c6c35263320547d7cbd8092014abd0bb920018e5，文件树一致。修复 #44 通过 #45 整合并留存原始提交。
正式入口 https://github.com/BiuBiuHu/mako/releases/tag/v0.9.1 与 https://biubiuhu.github.io/mako/ 。官网冻结提交 b99cf4c16c31c3b43e522b747ed0bdd4f858a8bc。
只发布 macOS 11+ Apple Silicon 的 CLI/SDK/Runtime/TUI 与静态官网。无移动端、GUI、Web 应用、托管服务、数据库或回调变更。用户配置的模型服务和凭据不变。
先验证签名公证包和草稿独立安装，再公开版本，同步官网，执行匿名下载、摘要核对、安装升级回退与生产终端回归、官网浏览器检查和至少 120 秒观察。受控测试使用本地模型模拟服务，避免付费调用。
回退使用 mako update --version 0.9.0 --force，官网回退至 827cb8ca66325cc4629743c6f7c16417cb70a2aa。隔离回退副本不改动用户会话或配置。
独立构建和官网 clone 位于 work/release-0.9.1，没有新增 Git worktree。原有 jackal/ 和三个未跟踪 HTML 保留，按文件摘要核对。本地安装程序和 ./mako 在公开版本验证后同步。

候选 5e9e1dfd8e609804239ea9c37d9caf53fa33b10c，官网 b99cf4c16c31c3b43e522b747ed0bdd4f858a8bc。

公开发布、官网上线、下载升级回退及观察完成，见 artifact-evidence.json 和 observation.json。
