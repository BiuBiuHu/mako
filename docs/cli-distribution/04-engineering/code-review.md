# 分发自审

## 版本历史
v1 · 2026-12-10 · 实现后自审，首次可安装发行。

## 当前决策与范围
保持产品当前名称、私有可见性与既有协议。升级逻辑只在 CLI host；SDK、Runtime 不依赖 GitHub 或 updater。成熟 self-replace 处理 Windows 文件替换。

已检查固定仓库/API origin 才发送令牌，跨 origin 重定向由 reqwest 丢弃 Authorization；不记录 token/response body；严格版本、目标匹配、长度上限与唯一摘要；先校验并运行 --version，再原子替换。安装在用户目录，失败与符号链接目标不会损坏旧文件；权限默认不变。CI 草稿仅 main 精确 commit，已有版本禁止覆盖，五平台都成功才能组装；私有仓库不伪造匿名安装能力。

## 验证与残余项
本地 workspace 测试、fmt、Clippy 已通过。真实 release 模式安装和五平台原生 runner 待验收，以 test-report 为最终结论。代码未接入签名/公证证书，SHA 校验依赖 HTTPS/GitHub 信任；不声称独立签名。Windows 发行检查发现既有命令取消只停止直接进程，已通过成熟 process-wrap Job Object 增加后代清理，并加入原生取消/超时副作用测试。原有 qwen-intro.html 不纳入提交。
