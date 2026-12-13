# Mako 0.6.0 测试与发布

## 冻结候选

源提交 3ef9f547f9bda754c3262e036881a8ed7a30b420，PR #22 合并为 7ca3223b34ba18c077f39f357d45c20ae4de0a14，两者 Git 文件树完全一致。官网候选 1bc2480f84ed9db9323c261dec5a6196a37a5f0e。本机从独立干净副本构建，macOS Apple Silicon，发布包支持 macOS 11+。下列日志保存在主工作区 work/release-0.6.0。

- Rust 格式化、Clippy、145 项测试通过。忽略 1 项默认关闭的钥匙串测试，另用真实钥匙串和临时测试凭证验证。build.log
- Developer ID 签名通过，Apple 公证 Accepted，任务 26a9b5a2-ba62-4cf4-bf4b-62866a1149bc。原始程序 SHA-256 为 9c03b3bb21980a72980dd8a9fc770a37c1c95059887356df8f08cb077b59c216。程序与回执的代码哈希、压缩包摘要均已核对。
- 11 组终端验收通过，覆盖启动、权限、会话、折叠、工作区、运行中插话、计划模式、初始化、上下文、Qwen 思考和凭证切换。另测暂停续跑、恢复旧会话和跨签名构建的凭证读取。使用本地模型模拟服务，未发送付费请求。pty-*.log
- /new 回车后立即输入草稿，不按 Esc，提示仅显示一次。F5 不显示旧结果，命令和写入重新审批。/resume 取消和恢复、覆盖差异、撤销取消和确认通过。
- Qwen 初次并发和单独测试分别在 180、177 字读取了上一帧。模拟流停止发送时终端尚在刷新。改为等待实际显示 198 字后取样，保留单块、最终字数、回放和回答检查。相同签名程序连续三次通过。parallel-qwen_reasoning.log、single-qwen_reasoning.log、midpoint-*.log。只更新验收脚本，不改变候选程序。
- 五项资产从草稿下载并与构建结果逐一比较。独立安装、签名、启动、会话和暂停续跑通过。draft-install.log、draft-*.log
- 官网本地页面版本、下载链接、锚点、安装脚本语法检查通过。site-preview.log

## 生产验证

[正式版本](https://github.com/BiuBiuHu/mako/releases/tag/v0.6.0) 于 2026-12-13T01:50:40Z 公开。标签指向冻结候选，五个文件均与草稿和构建副本一致。首轮匿名下载有短暂 404，重试后全部通过。压缩包解压启动、0.5.1 原版升级、0.6.0 指定版本重装和官网脚本独立安装的程序均与 Apple 公证回执的 SHA-256 一致。再次运行 codesign --check-notarization 通过。

公开包验证了新建会话后立即输入、授权隔离、F5、恢复会话、撤销、启动、审批、工作区、暂停续跑、折叠和思考流。证据见 public-*.log、update.log、website-install.log 和 notarization-verified.log。运行日志来自真实客户端和本地模型测试，不涉及线上模型或数据库。

[官网](https://biubiuhu.github.io/mako/) 构建后 133 秒复核了首页、下载说明、安装脚本、全部五个文件、最新发布、标签及升级查询，均与冻结版本一致。结果见 ../06-ops/observation.json。未在另一台全新 Mac 上验证浏览器隔离下载后的首次启动。

隔离副本从 0.6.0 回退到 0.5.1，再升级到 0.6.0，两次均与对应版本原始文件逐字节一致。见 rollback.log。
