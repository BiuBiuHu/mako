# Terminal-Bench 全量评测报告：68 道有效题通过 54 道，失败都去哪了

> 评测时间：2026-12-16
> 版本：Mako 0.10.0 + [PR #52](https://github.com/BiuBiuHu/mako/pull/52)（长命令、后台任务、绝对路径修复）
> 模型：千问 Token Plan `qwen4-max`（内置 provider `qwen-token-plan`）
> 评测脚本：[PR #50](https://github.com/BiuBiuHu/mako/pull/50)，[terminal-bench 技术方案](../terminal-bench/04-engineering/technical-design.md)
> 前情：[06 跑 Terminal-Bench 才发现：Mako 根本跑不了超过两分钟的任务](06-terminal-bench-long-commands.md)
> 关键词：基准测试、失败归因、评测环境、并发与端口、磁盘、额度

## 1. 结论

| | 数量 |
|---|---|
| Terminal-Bench 2.0 题目总数 | 89 |
| 题目本身已失效（不计入） | 2（qemu-startup、qemu-alpine-ssh） |
| 已跑完的有效题 | **68** |
| 通过 | **54（79.4%）** |
| 没跑完（Token Plan 月额度用完） | 19 |

按难度分：

| 难度 | 通过 / 有效题数 |
|---|---|
| 简单 | 4 / 4 |
| 中等 | 35 / 42 |
| 困难 | 15 / 22 |

14 道失败题逐一看过轨迹（`session.json`）后，**没有发现新的 Mako 问题**。06 篇修复的长命令和后台任务问题，在全量评测里也确认生效了，比如 install-windows-3.11 的 QEMU 虚拟机在 Mako 退出后一直在后台运行。

资源消耗（64 道有统计的题，超时被杀的题拿不到 usage）：输入 4113 万 token，其中 86% 命中缓存；输出 121 万 token。单题用时中位数 4.6 分钟，68 道题的 agent 时间合计约 8 小时（并发 3）。

> 注意：这只是单轮成绩。小样本里同一道题两次结果不同的情况出现过（mteb-leaderboard 一次错、一次对；compile-compcert 两次通过、一次超时），所以单题的成败不要过度解读，分数上下浮动几个百分点都正常。

## 2. 失败归因

把 14 道失败分成三类。分类的依据是：**换一个更好的模型或更多的时间能不能过**（模型的问题），**换一个评测环境能不能过**（环境的问题），**改 Mako 的代码能不能过**（Mako 的问题）。

### 2.1 模型答错或理解错题意（9 道）

| 题目 | 怎么错的 |
|---|---|
| adaptive-rejection-sampler | 参数校验写得太严，测试传的边界值被自己的检查拒绝了 |
| bn-fit-modify | 学出来的贝叶斯网络，有一条边方向反了（M→R 写成 R→M） |
| configure-git-webserver | 题目说“登录我自己配”，模型就没起 sshd；但测试要用 `git@localhost` 加密码去 clone |
| dna-assembly | 引物长度 47，超过了题目要求的 45 |
| extract-elf | PIE 程序的加载基址猜错，地址全都对不上 |
| install-windows-3.11 | 虚拟机、VNC、键盘控制都做好了，但 QEMU 监控 socket 放在 `/app/run/`，测试找的是 `/tmp/qemu-monitor.sock` |
| nginx-request-logging | 自定义的日志格式里，状态码的位置不符合测试的正则 |
| raman-fitting | 单位换算错了（波长和波数没转换），拟合出来的峰位差了一个数量级 |
| sam-cell-seg | 自己的 demo 数据能跑，换成测试数据就崩溃 |

这些都是模型能力或审题的问题。比较有代表性的是 configure-git-webserver 和 install-windows：题目里隐含了约定（“我会登录”其实指的是用密码登录 git 用户；“允许程序化键盘输入”其实指的是固定路径的监控 socket），模型没读出来。这类失败靠改 agent 框架解决不了。

### 2.2 超时（3 道）

| 题目 | 情况 |
|---|---|
| caffe-cifar-10 | 编译成功、训练也跑起来了，20 分钟时限内没跑完 500 步（06 篇第 6 节） |
| compile-compcert | 小样本里两次都通过，这次超时：同时还有另外两道重度编译题在抢 4 个核 |
| model-extraction-relu-logits | 一直在试不同的攻击方法，没先写出一个结果文件 |

前两道主要是算力问题。官方评测一般每道题独占资源，而这台云端机器只有 4 核，同时跑 3 道题。第三道跟 06 篇里的 train-fasttext 一样，是模型的策略问题：长任务里没有先交一个能交的结果。这一点可以在系统提示词里提醒（“有时限的任务，先产出一个合格的结果，再继续优化”），但它属于提示词调优，不是 bug，先记下来。

### 2.3 评测环境拦截（2 道）

| 题目 | 情况 |
|---|---|
| extract-moves-from-video | YouTube 视频流（googlevideo.com）返回 403；模型又尝试从 GitHub 下载 PO token 工具，被云端的 GitHub 代理拦了（“GitHub access to this repository is not enabled”） |
| filter-js-from-html | 测试脚本要从 GitHub 下载一个 XSS 测试集的压缩包，同样被 GitHub 代理拦了，返回 403。这道题还另有一个模型的错误（改动了干净的 HTML），所以就算环境正常也过不了 |

云端会话对 github.com 做了一层访问控制：`git clone` 公开仓库可以，但压缩包下载、API 和 raw 文件只允许本会话附加过的仓库。这在官方环境里不存在。

### 2.4 题目失效（2 道，不计入）

qemu-startup 和 qemu-alpine-ssh：Mako 都完成了任务（自己用 telnet/ssh 验证过），但测试脚本第一步要 `apt-get install curl`，而 Debian bullseye-security 源里对应版本的软件包已经下架（404），测试根本跑不起来。这是基准题目随时间“腐烂”，跟 agent 无关。

## 3. 评测环境踩过的坑

全量跑起来以后，暴露的问题主要在评测环境，而不是 Mako。这些都已经修进了评测脚本（PR #50），记下来给以后参考：

1. **宿主网络让并发题目互相抢端口。** 第一版为了让容器能访问只监听 `127.0.0.1` 的出口代理，用了 `network_mode: host`。跑到 configure-git-webserver 时发现，它要在容器里起 sshd（22）和 nginx（8080），共用宿主网络时，这些端口会和别的题目、甚至宿主本身冲突。后来改成每道题保留独立网络，让 `http_shim.py` 监听 `0.0.0.0`（只放行 Docker 网桥地址），容器通过 `host-gateway` 走它出网。这道题换成独立网络后仍然失败，但那是 2.1 里模型的问题，测试结论不再被环境污染。
2. **题目镜像会把磁盘撑满。** 89 道题的镜像加起来有好几十 GB，跑到第 32 道时磁盘满了（`No space left on device`），Harbor 直接崩溃。现在用一个后台循环，每 3 分钟执行一次 `docker image prune -af`，只删没有容器在用的镜像。
3. **Docker Hub 匿名拉取会被限流**（429 Too Many Requests）。对 compose 启动失败（`RuntimeError`）自动重试 2 次。
4. **云端会话重启以后，代理端口会变。** `run.sh` 每次运行时，都按当前的 `$HTTPS_PROXY` 重新渲染 overlay。重启会杀掉正在跑的 job，所以补跑时开一个新 job，只放没完成的题；不要用 `harbor job resume`，它会沿用旧的端口。
5. **额度。** 跑到第 79 道时，Token Plan 的月额度用完了，接口返回 `insufficient_quota`。Mako 把这个错误如实显示出来并以退出码 1 结束，没有卡住，也没有假装完成。全量评测加上小样本，前后大约用了 6000 万 token。下次跑全量前，要先确认额度够用。

## 4. 下一步

- **补跑剩下的 19 道**（Token Plan 额度 2027-01-16 重置）：`quota_hit.txt` 里的 10 道，加上没开始的 9 道。直接用 `full.sh` 续跑，它会跳过已有有效结果的题。
- **多跑几轮取平均**：单轮分数波动明显，至少跑 3 轮，才能比较不同版本或不同模型。
- **值得观察的 Mako 侧现象**：
  - 网页内容的上下文成本：mteb-leaderboard 一道题就用了 850 万输入 token（模型反复抓取网页存档，整页内容进了上下文）。可以考虑给 `web_fetch` 和命令输出加更积极的摘要或截断。
  - 有时限任务的策略提示：先交一个合格的结果，再继续优化（2.2）。
- **评测环境**：GitHub 压缩包和 API 被拦，是云端会话特有的限制。要拿到和官方可比的分数，最好在一台网络不受限、核数更多的机器上跑。

## 5. 经验

1. **先怀疑评测环境，再怀疑被测对象。** 这次全量评测发现的“新问题”，全都出在评测环境里：端口冲突、磁盘、限流、代理端口、GitHub 拦截。如果不先把这些排除掉，就会把环境造成的失败算到 Mako 头上，甚至去“修”根本不存在的 bug。
2. **每道失败都要看轨迹，不能只看分数。** 一道题挂了，可能是模型答错、算力不够、网络被拦、题目失效，也可能是 agent 有 bug。只有 `session.json` 能区分这些情况。这次 14 道失败，逐题看完大约花了 1 小时，换来的结论是“框架层面暂时没有新的阻塞问题”，这本身就很有价值。
3. **基准分数是模型、agent 和环境的乘积。** 同一个 Mako，换模型、换机器、换网络，分数都会变。对外说分数时，要把这三者都写清楚。
