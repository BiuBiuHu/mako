# CLI 发行入口

## 版本历史
v1 · 2026-12-10 · 首次发行事实源。

## 当前决策
唯一仓库 BiuBiuHu/codingAgent，默认分支 main，私有权限不变。产品名称讨论不改变当前入口。

- GitHub 项目：https://github.com/BiuBiuHu/codingAgent
- 正式发布：https://github.com/BiuBiuHu/codingAgent/releases/latest
- 固定候选：https://github.com/BiuBiuHu/codingAgent/releases/tag/v0.4.0
- 元数据：https://api.github.com/repos/BiuBiuHu/codingAgent/releases/latest
- 固定版本元数据：https://api.github.com/repos/BiuBiuHu/codingAgent/releases/tags/v0.4.0
- 安装脚本：对应 Release 的 install.sh / install.ps1（版本化脚本固定目标版本）。
- 更新：CLI update → GitHub API → SHA256SUMS + 对应 target 独立二进制 → 临时文件 → 版本验证 → self-replace。
- 初装 Unix：GitHub 公开下载 URL，失败后已授权 gh 下载私有资产；Windows 使用 API JSON + 下载。
- 上游 provider：模型默认配置和凭证继续由既有 CLI host 管理，分发检查不调用 provider。

无 Web/移动端 GUI 发布、服务端、DB、OAuth 回调、自有域名、schema/queue/cron 或生产 API 迁移。本次各 OS CLI 同一版本、同一源码 SHA；GUI 未来计划不能冒充已交付端。
