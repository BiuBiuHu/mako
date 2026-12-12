# 0.5.0 主干与工作树归位

Code PR #18 merge bd3e7949c6180665e81c5376d1048a9d2cebb1fe，候选 984824f0a847b31e4f9152b1886e5699892600db 已在远端 main。构建后的分支变更仅验收脚本底栏等待条件，Cargo、apps、crates、install.sh 与候选完全相同。Release PR #19 为发布记录分支，基于同一 main，随后核销合并、切 main 与远端同步。

本次创建的唯一临时 worktree 是主仓库 work/release-0.5.0/site，分支 codex/release-site-0.5.0 / c5e250db85306ffa29eb0ac2c5c0d3fc47b103a0。三个官网文件已提交，完整源码归档到主仓库 work/release-0.5.0/site-preview；确认干净、无运行服务和唯一未保存产物后，git worktree remove 正常移除，未用 force。提交已推送既有独立生产分支 gh-pages，Pages 实际 built 精确提交；官网孤立分支不强行合入 CLI 文件树。

当前只保留主工作区，无其它需求 worktree 被改变。未处理 fix/input-cursor 等其它分支。dist/release-0.5.0、初轮候选、原始日志、公开/草稿下载、探针与截图均保留主工作区 work/release-0.5.0，未随临时 worktree 删除。三个既有未跟踪 HTML 与 checkpoint 摘要一致，构建检查临时排除后最终恢复原 info/exclude；不纳入提交。

最终主干同步与完整门禁回执保存在 work/release-0.5.0/final-reconciliation.json，避免为归位日志反复创建提交或工作树。
