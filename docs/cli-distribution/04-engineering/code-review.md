# 分发自审

## 版本历史
v1 · 2026-12-10 · 实现后自审，首次可安装发行。

## 当前决策与范围
保持产品当前名称、私有可见性与既有协议。升级逻辑只在 CLI host；SDK、Runtime 不依赖 GitHub 或 updater。成熟 self-replace 处理 Windows 文件替换。

已检查固定仓库/API origin 才发送令牌，跨 origin 重定向由 reqwest 丢弃 Authorization；不记录 token/response body；严格版本、目标匹配、长度上限与唯一摘要；先校验并运行 --version，再原子替换。安装在用户目录，失败与符号链接目标不会损坏旧文件；权限默认不变。CI 草稿仅 main 精确 commit，已有版本禁止覆盖，五平台都成功才能组装；私有仓库不伪造匿名安装能力。

## 验证与残余项
本地 workspace 测试、fmt、Clippy 已通过。真实 release 模式安装和五平台原生 runner 待验收，以 test-report 为最终结论。代码未接入签名/公证证书，SHA 校验依赖 HTTPS/GitHub 信任；不声称独立签名。Windows 发行检查发现既有命令取消只停止直接进程，已通过成熟 process-wrap Job Object 增加后代清理，并加入原生取消/超时副作用测试。原有 qwen-intro.html 不纳入提交。

## v2 Mako 品牌自审
CLI/包/目录/TUI/提示词/安装资产统一为 Mako。旧 keyring service 有意保留；旧 `.han-agent/ui.json` 只读恢复并保留会话相对路径，新设置写 `.mako`。旧项目 skills 在新目录之前扫描，新目录同名覆盖有诊断。旧 `./han-agent` 只转发新启动器；当前手册改名，历史测试记录保持原事实。PowerShell 源码保留 BOM 以兼容 Windows PowerShell 5.1；Windows 安装测试使用系统 PowerShell，无 Cargo PATH。

最终发布自审追加：每个平台打包时核对 checkout SHA 与原生 rustc host，既有版本/tag 禁止复用，updater 强制 HTTPS（仅单测 loopback 使用 HTTP）。PowerShell 5.1 将 File.Replace 第三个 `$null` 参数绑定为空字符串，真实重复安装失败；已改为同一临时目录中的有效备份路径，保留原子替换和失败保留旧文件。再次原生通过前不发布。工作流静态 actionlint 通过。
