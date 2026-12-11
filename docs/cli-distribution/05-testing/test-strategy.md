# 分发测试策略

## 版本历史
v1 · 2026-12-10 · 新增 CLI 分发场景；采用风险驱动验收。

## 当前决策
发布门禁执行全 workspace 测试，原因是首次五平台发行；Unix PTY 覆盖 TUI，Windows 覆盖原生二进制/安装器/命令工具。无需真实模型付费调用。

| 需求 | 验收 | 副作用约束 |
|---|---|---|
| DIST-001 五平台包 | 原生 runner 编译、--version/providers、包摘要和元数据校验 | 构建精确 commit，不混包 |
| DIST-002 无 Rust 安装 | 隔离用户目录、限制 PATH 后下载安装，运行实际 CLI | 不用 Cargo、不改项目或凭证 |
| DIST-003 安全升级 | 假 GitHub API 提供新版本，--check 不写，更新后 --version；损坏/缺包/旧版本/断网 | 失败保留旧二进制、令牌不输出 |
| DIST-004 正式发布 | draft 验收、正式 API latest 与 tag/commit/摘要一致 | 私有可见性不变、无资产覆盖 |
| DIST-005 原功能 | Unix 现有审批/工作台 PTY，原生平台工具回归 | 审批默认拒绝与会话不被更新清理 |

必测：以上 P0/P1。条件扩展：Windows 原生测试发现路径/命令差异时修复并复验。明确不测：真实收费模型、多端 GUI、签名证书（尚无配置）、musl/32 位/Windows ARM（不在目标矩阵）。证据保存在 CI 和 work/distribution，正式结论写 test-report.md。
