# 0.5.1 主干与工作树归位

Code PR #20 merge 9b93f3c8860ae40d43498e7d807b774893c93feb，候选 60ee30d7db353bce1fb92f50019ce320b387e83e 已在远端 main。构建后的发布记录仅文档，未修改运行源码或安装入口，Cargo、apps、crates、install.sh 与候选完全相同。Release PR #21 为发布记录分支，基于同一 main，随后核销合并、切 main 与远端同步。

本次创建的唯一临时 worktree 是主仓库 work/release-0.5.1/site，分支 codex/release-site-0.5.1 / 4e590b0e205651745ed7e782371c10d6a201ac18。三个官网文件已提交，完整源码归档到主仓库 work/release-0.5.1/site-preview；确认干净、无运行服务和唯一未保存产物后，git worktree remove 正常移除，未用 force。提交已推送既有独立生产分支 gh-pages，Pages 实际 built 精确提交；官网孤立分支不强行合入 CLI 文件树。

当前只保留主工作区，无其它需求 worktree 被改变。未处理 fix/input-cursor 等其它分支。dist/release-0.5.1、原始日志、公开/草稿下载、探针与截图均保留主工作区 work/release-0.5.1，未随临时 worktree 删除。三个既有未跟踪 HTML 与 checkpoint 摘要一致，构建检查临时排除后最终恢复原 info/exclude；不纳入提交。

最终主干同步与完整门禁回执保存在 work/release-0.5.1/final-reconciliation.json，避免为归位日志反复创建提交或工作树。
