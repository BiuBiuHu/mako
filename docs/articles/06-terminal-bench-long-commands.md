# 跑 Terminal-Bench 才发现：Mako 根本跑不了超过两分钟的任务

> 对应修复：[PR #52](https://github.com/BiuBiuHu/mako/pull/52)（2026-12-16）
> 评测脚本：[PR #50](https://github.com/BiuBiuHu/mako/pull/50)，[terminal-bench 技术方案](../terminal-bench/04-engineering/technical-design.md)
> 技术方案：[workspace-tools](../workspace-tools/04-engineering/technical-design.md) §4、§6
> 关键词：Terminal-Bench、Harbor、进程组、`SIGKILL`、RAII、`std::mem::forget`、`nohup`、绝对路径

## 1. 背景：第一次拿到客观分数

之前每做完一个功能，都会写 PTY 验收脚本，配一个模拟模型来跑。这能证明“功能按设计工作”，但证明不了“真实模型配上 Mako，能不能把活干完”。所以这次接入了 [Terminal-Bench 2.0](https://www.tbench.ai/)：89 道真实的命令行任务，每道题给一个 Docker 容器和一段任务描述，比如“编译 CompCert”、“用 Caffe 在 CIFAR-10 上训练 500 步”、“在 QEMU 里启动 Alpine，让我能 telnet 进去”。agent 干完后跑 pytest 判分，通过记 1 分，否则 0 分。

接入方式见评测脚本的技术方案。简单说：用 Harbor 框架，把静态编译的 `mako` 传进容器，然后执行 `mako run --allow-write --allow-shell`。模型用千问 Token Plan 的 `qwen4-max`。

先随机抽 10 道题跑基线（种子固定为 7，这批题恰好都是中等和困难难度）：

| 题目 | 难度 | 结果 | 失败原因 |
|---|---|---|---|
| circuit-fibsqrt | 难 | ✅ | |
| compile-compcert | 中 | ✅ | |
| distribution-search | 中 | ✅ | |
| llm-inference-batching-scheduler | 难 | ✅ | |
| rstan-to-pystan | 中 | ✅ | |
| caffe-cifar-10 | 中 | ❌ | **超时：编译和训练每次都在 120 秒时被杀** |
| mteb-leaderboard | 中 | ❌ | 模型判断错了（答案选错），不是 Mako 的问题 |
| qemu-startup | 中 | ❌（无效） | Mako 已经完成任务，但测试脚本 `apt-get install curl` 时，Debian bullseye-security 的软件包已经下架（404），题目本身失效了 |
| mcmc-sampling-stan | 难 | ✅ | |
| train-fasttext | 难 | ❌ | 模型的问题：训练时自己做了文本预处理（小写化、拆标点），本地测试达到 0.636；但评测用原始文本，准确率只有 0.216 |

本文讲的是 caffe-cifar-10 暴露出来的问题，以及顺带发现的另一个小问题。

## 2. 现象：模型很努力，但每次都在 120 秒时被打断

caffe-cifar-10 这道题，Mako 用了 98 条消息、31 次 `run_command`，最后撞上了题目 20 分钟的总时限。翻 `session.json` 看它到底卡在哪：

```text
#10 apt-get install -y build-essential cmake libprotobuf-dev ... （装 Caffe 依赖）
    -> {"error":"命令超过 120 秒，已终止","timed_out":true}
#78 make -j4 > /tmp/make.log 2>&1
    -> {"error":"命令超过 120 秒，已终止","timed_out":true}
#80 make -j4 > /tmp/make2.log 2>&1        （再试一次，从断点继续编译）
    -> {"error":"命令超过 120 秒，已终止","timed_out":true}
#95 ./build/tools/caffe train --solver=... | tee training_output.txt
    -> {"error":"命令超过 120 秒，已终止","timed_out":true}
```

装依赖、编译、训练，每一步都比 120 秒长。`run_command` 的 `timeout_secs` 写死在 `1..=120`，所以模型就算想等也等不了。

更有意思的是中间这几步。模型自己意识到了“前台等不了，那就放到后台”，还专门做了个实验来验证：

```text
#70 (setsid sh -c 'sleep 15; echo SURVIVED > /tmp/survive_test2' </dev/null >/dev/null 2>&1 &); echo launched
#72 sleep 16; cat /tmp/survive_test2 || echo KILLED
    -> KILLED
```

**连用 `setsid` 脱离出去的进程都被杀了。** 模型由此得出结论：“这个环境不允许后台任务”。之后它只能把编译拆成很多段，每段在 120 秒内被杀，再从断点继续 `make`。到了训练这一步，没法拆了：每次训练跑到一半就被杀，最终整道题超时。

这是 Mako 的问题，不是模型的问题。人类工程师碰到这种限制，也只能干瞪眼。

## 3. 排查：后台进程是怎么死的

先在宿主上复现。写一个模拟模型，让它调用一次 `run_command`，命令内容由环境变量指定：

```bash
MOCK_CMD="echo ran > /tmp/t0; \
  (setsid sh -c 'sleep 5; echo S > /tmp/t1' </dev/null >/dev/null 2>&1 &); \
  nohup sh -c 'sleep 5; echo N > /tmp/t2' >/dev/null 2>&1 & echo ok"
```

5 秒后只有 `/tmp/t0` 存在，`t1` 和 `t2` 都没有。可以稳定复现。

再看 `crates/mako-sdk/src/tools.rs` 的 `run_command`：

```rust
command.process_group(0);                 // 命令自己是一个新进程组的组长
let mut child = command.spawn()?;
let _group = ProcessGroup(child.id()? as i32);
// ... 等 shell 退出，最多 timeout_secs
// ... shell 退出后，再给 2 秒宽限期把管道里剩下的输出读完
```

```rust
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        unsafe { libc::kill(-self.0, libc::SIGKILL); }   // 负 PID = 整个进程组
    }
}
```

问题出在 `Drop` 上。`ProcessGroup` 是一个 RAII 守卫：不管函数从哪条路径退出（超时、future 被取消、panic、**正常返回**），离开作用域时都会给整个进程组发 `SIGKILL`。前三种情况本来就该杀，但正常返回时也杀，就把所有后台任务一起带走了：

- `nohup cmd > log 2>&1 &`：`nohup` 只忽略 `SIGHUP`，进程还留在同一个进程组里，`SIGKILL` 照样能杀掉它。
- `(setsid daemon &)`：`setsid` 确实会建一个新会话，脱离原进程组。但外层 shell 执行完 `echo ok` 马上就退出了，输出也在 2 秒宽限期之前就读完了，`Drop` 在几毫秒内就会触发。这时 `setsid` 程序很可能还没来得及调用 `setsid()`，就在原进程组里被一起杀掉了。这是一场必输的竞争。

这个 `Drop` 是 P0 加固时加的，当时要解决“超时只杀了 shell，留下孤儿进程”的问题（见 workspace-tools 技术方案 §6.2）。它把“该杀”的情况都覆盖到了，却没有区分出“不该杀”的那一种。

## 4. 方案与取舍

### 4.1 什么时候该保留后台进程

关键是找到一个可靠的信号，区分“有意放到后台的任务”和“忘了管的子进程”。我们用的信号是：**它还占不占着我们的输出管道。**

| 情况 | 例子 | 处理 |
|---|---|---|
| 超时 | `make`（前台）跑了 600 秒还没完 | 整组杀掉（不变） |
| future 被取消 | 用户按 Esc | 整组杀掉（不变，`Drop` 负责） |
| shell 退出了，但 2 秒后还有进程占着管道 | `sleep 30 &`、`npm start &`（没重定向） | 整组杀掉（不变），`note` 里提示改用 `nohup cmd > log 2>&1 &` |
| shell 退出了，管道都已关闭 | `nohup make > build.log 2>&1 &`、`qemu -daemonize` | **保留**（新增） |

第三种情况保持原样，原因是：后台进程如果还在往我们的管道里写，Mako 一停止读取，它迟早会因为 `SIGPIPE` 或者管道写满而卡住、崩溃，留着也没用。而且这种写法通常就是忘了重定向。

实现很小：

```rust
#[cfg(unix)]
if status.is_some() && !background_terminated {
    group.release();          // 内部是 std::mem::forget(self)
}
```

`std::mem::forget` 会“忘掉”这个值，不执行它的 `Drop`。`release(self)` 按值接收 `self`，调用之后 `group` 就被 move 走了，编译器能保证后面不会再有人用它。Rust 支持“只在某个分支里 move”：其他分支在离开作用域时仍会正常 drop，也就是正常杀进程组。取消的路径也不受影响：future 被丢弃时，代码根本走不到这一行，`Drop` 照常执行。

### 4.2 超时上限：120 → 600 秒

只修后台任务还不够，模型最自然的写法还是前台直接 `make`。参考其他 agent 的做法，单条命令最长允许 10 分钟（`MAX_COMMAND_TIMEOUT_SECS = 600`），默认值仍然是 30 秒。工具描述里还明确写了：

> For work that may take longer, start it in the background with its output redirected to a file, e.g. `nohup make > build.log 2>&1 &`, then poll the log in later calls.

超时的错误信息也改了，不再只说“已终止”，而是告诉模型下一步该怎么做（调大 `timeout_secs`，或者放到后台）。模型是按工具的反馈来行动的，错误信息本身就是提示词。

**为什么不干脆不设上限？** 一条命令卡死（比如等网络、等输入），就会把整个 agent 一起卡住。在 TUI 里用户还能按 Esc，但在 `mako run` 这种无人值守的场景下，就只能干等。600 秒是个折中：大多数编译和安装都够用，真的更久的任务就走后台。

**放弃的方案：做一个专门的后台任务工具**（比如 Claude Code 的 `run_in_background`，再配一个查看输出的工具）。这个方案更完整，可以列出任务、读增量输出、按 ID 杀任务，但要新增两三个工具和一套任务表，还要处理会话恢复。目前 `nohup` 加日志文件已经能覆盖绝大多数场景，而且所有模型都会用，先用最小的改动解决问题，以后需要再加。

### 4.3 顺带修的：工作区内的绝对路径

统计 6 道题的工具调用时，发现 5 道题都碰到过 `禁止绝对路径`：

```text
read_file  {"path": "/app/sim.c"}
list_files {"path": "/app"}
grep       {"path": "/app/caffe/src", ...}
read_file  {"path": "/app/caffe/Makefile.config.example"}
```

工作区就是 `/app`。题目描述里写的、命令输出里打印的，全都是绝对路径，模型照抄过来很正常。以前 `resolve_in` 一律拒绝绝对路径，模型每次都要多浪费一轮。更糟的是，它可能干脆不用文件工具了，改用 `sed -i` 去编辑文件，这样就绕开了 `edit_file` 的“必须唯一匹配”保护。

修复：绝对路径如果以工作区根开头，就去掉前缀，当作相对路径继续检查；不在工作区内的，依然拒绝，并提示“工作区外的文件请用 run_command”。这不会扩大可访问的范围：去掉前缀后剩下的部分，照样要逐个分量检查 `..`、符号链接和 `.git`。

## 5. 验证

新增 5 个单元测试（`crates/mako-sdk/tests/tools.rs`），在旧代码上全部失败，在新代码上全部通过：

| 测试 | 旧代码 | 新代码 |
|---|---|---|
| `background_job_with_redirected_output_keeps_running` | ❌ 后台任务被杀 | ✅ |
| `detached_daemon_started_right_before_exit_keeps_running` | ❌ setsid 竞争失败 | ✅ |
| `long_timeouts_up_to_ten_minutes_are_accepted` | ❌ 601 以下也拒绝 | ✅ |
| `absolute_paths_inside_workspace_are_accepted` | ❌ | ✅ |
| `absolute_paths_outside_workspace_are_still_rejected` | ✅ | ✅（安全边界没变） |

原有的 `timeout_terminates_descendants_before_delayed_side_effect`（超时整组杀）、`cancelling_command_future_terminates_process_group`（取消整组杀）、`finished_command_with_background_child_is_not_reported_as_timeout`（占着管道的后台进程会被杀并给出提示）都还通过，说明该杀的情况仍然会杀。`cargo test --workspace` 全部通过。

用修复版在同一批题上复跑的结果见第 6 节。

## 6. 复跑结果

用修复后的二进制，在同一批题上复跑一遍（qemu-startup 题目已失效，不跑）。模型、配置、并发都不变：

| 题目 | 修复前 | 修复后 | 备注 |
|---|---|---|---|
| circuit-fibsqrt | ✅ | ✅ | |
| compile-compcert | ✅ | ✅ | |
| distribution-search | ✅ | ✅ | |
| llm-inference-batching-scheduler | ✅ | ✅ | |
| mcmc-sampling-stan | ✅ | ✅ | |
| rstan-to-pystan | ✅ | ✅ | |
| mteb-leaderboard | ❌ | ✅ | 模型这次选对了答案，跟修复无关（模型输出本身有随机性） |
| caffe-cifar-10 | ❌ | ❌ | **行为变了**，详见下文 |
| train-fasttext | ❌ | ❌ | 这次是超时：后台训练一切正常，但模型一直在调参和量化实验，60 分钟里始终没先存一个达标的 `model.bin` |
| **合计（9 道有效题）** | **6** | **7** | |

只跑一轮、只有 9 道题，分数的差别里混着模型的随机性：mteb 那一分就跟修复无关。所以更能说明问题的是**行为上的统计**（从每道题的 `session.json` 统计）：

| 指标（9 道题合计） | 修复前 | 修复后 |
|---|---|---|
| 文件工具因为绝对路径被拒的题数 | 7 | **1**（这次是往工作区外的 `/tmp` 写文件，按设计拒绝） |
| 命令超时（`timed_out: true`）次数 | 5 | **1**（模型自己把 `sleep 180` 塞进了一条 400 秒的命令） |
| 用 `nohup ... &` 放到后台的调用次数 | 16 | **27**（而且后台任务这次真的跑完了） |

caffe-cifar-10 仍然失败，但失败的方式完全变了：

- 修复前：装依赖、编译、训练全都被 120 秒打断，Caffe 一直没编出来。
- 修复后：模型一开始就用 `nohup apt-get install ... > apt_install.log &` 在后台装依赖，同时去 clone 代码、修 OpenCV 4 的兼容性问题；然后 `nohup make -j4 > caffe_build.log &`，每隔 1 到 3 分钟用 `sleep 120; tail caffe_build.log` 查看进度，**大约 6 分钟就编译完成**，数据集也准备好了，训练也跑起来了。最后差在两件事上：一是模型同时启动了 `make runtest`（跑 Caffe 全部单元测试），跟训练抢 CPU；二是评测机只有 4 核，同时还在跑另一道题。结果 20 分钟用完时，训练还没到 500 步。这是模型的决策问题加上评测机算力不够，Mako 的工具链已经不再是瓶颈。

另外，mteb-leaderboard 这次消耗了 850 万输入 token（缓存命中 93%），是其他题的好几倍：模型反复抓取网页存档，网页内容整页塞进了上下文。这是下一个值得看的问题（web 内容的上下文成本），留到后续评测。

## 7. 经验

1. **RAII 守卫要想清楚“正常路径”该不该清理。** `Drop` 很适合用来保证“异常路径一定清理”，但它分不清是正常返回还是异常退出。如果正常路径需要保留资源，就要显式写一个 `release()`/`disarm()`，而不是让所有路径共用同一个析构逻辑。
2. **限制要配上出路。** 120 秒的上限本身问题不大，问题是超时以后模型没有任何办法绕过去：后台任务也会被杀，错误信息也没告诉它该怎么办。每一个限制都要回答“那我该怎么做”，最好把答案直接写进错误信息。
3. **看轨迹比看分数有用。** 分数只说明 caffe 这道题挂了，`session.json` 才说明为什么挂：模型自己做了实验，证明“后台任务会被杀”，然后得出了一个错误但合理的结论。基准测试最大的价值，是让人看到真实模型在真实任务上的行为。
4. **区分 Mako 的问题、模型的问题和题目的问题。** 这批 10 道题里，只有 caffe 是 Mako 的问题；mteb 是模型答错了；qemu 是题目依赖的软件源下架了。不分清楚就改代码，很容易修错地方。
