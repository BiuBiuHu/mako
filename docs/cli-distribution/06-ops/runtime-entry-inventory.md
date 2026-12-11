# CLI 发行入口

## 版本历史
v2 · 2026-12-11 · 收缩为 macOS Apple Silicon，本地构建为默认路径。

## 当前决策
唯一仓库 BiuBiuHu/codingAgent，默认分支 main，私有权限不变。产品名称讨论不改变当前入口。

- GitHub 项目：https://github.com/BiuBiuHu/codingAgent
- 正式发布：https://github.com/BiuBiuHu/codingAgent/releases/latest
- 固定候选：https://github.com/BiuBiuHu/codingAgent/releases/tag/v0.4.0
- 元数据：https://api.github.com/repos/BiuBiuHu/codingAgent/releases/latest
- 固定版本元数据：https://api.github.com/repos/BiuBiuHu/codingAgent/releases/tags/v0.4.0
- 安装脚本：对应 Release 的 install.sh（版本化脚本固定目标版本）。
- 更新：CLI update → GitHub API → SHA256SUMS + 对应 target 独立二进制 → 临时文件 → 版本验证 → self-replace。
- 初装 macOS Apple Silicon：GitHub 公开下载 URL，失败后已授权 gh 下载私有资产。
- 上游 provider：模型默认配置和凭证继续由既有 CLI host 管理，分发检查不调用 provider。

无 Web/移动端 GUI 发布、服务端、DB、OAuth 回调、自有域名、schema/queue/cron 或生产 API 迁移。本次仅发布 aarch64-apple-darwin CLI；GUI 未来计划不能冒充已交付端。

默认构建入口：`scripts/release_local.sh`。所有 Actions 工作流仅手动触发；当前云端编译与安装验收仅针对 Apple Silicon。历史多平台记录不代表当前支持范围。
