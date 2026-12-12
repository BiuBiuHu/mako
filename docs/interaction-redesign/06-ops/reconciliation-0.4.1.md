# 0.4.1 归位与工作树记录

本次只创建过临时官网 worktree：主仓库下 work/release-0.4.1/site，分支 codex/release-site-0.4.1。三个官网文件已提交为 ccb75ac9a3c58cf74eeac7b8fa60958bb9ba7758，完整源码已归档至主仓库 work/release-0.4.1/site-preview，随后干净地执行 git worktree remove（未使用 force），无待保存文件或运行服务；正式推送 gh-pages 后 Pages 精确 built 该提交。官网独立 gh-pages 历史不会强行归并到 CLI 文件树。

主仓库 worktree 始终保留；无其它需求 worktree，未修改 fix/input-cursor 等其它需求分支。原始三个未跟踪 HTML 在构建期间仅临时 info/exclude，SHA-256 已保存 checkpoint.json，不纳入候选/PR；最终恢复原 exclude 配置并再次复核字节。

候选 2488cecee938372e77239b1ef0536a6e94cd361f 为 main 的祖先；Code PR #15 merge 9ac10198d80c0742a82b9a9e6a07525812751d5e。主 Agent 已用 git diff 核对运行源码树与原构建输入一致。当前 Release PR #17 仅发布记录，将在完整验收后合并，随后 git switch main / git pull --ff-only。所有安装包、下载、探针代码、PTY 输出和观察证据留在主仓库 dist/release-0.4.1 与 work/release-0.4.1，未随临时 worktree 删除。

检查时只有主工作区，tracked 源码无修改；本地 main 已同步 9ac1019，发布记录分支基于同一 main，无其它工作树待同步。检查期间临时排除的三个 HTML 已与 checkpoint 摘要逐一比对；最终还原本地 exclude 后仅这三个既有未跟踪文件可见。临时 worktree 源码、资产与证据均已保存在主工作区。
