# Terminal-Bench 评测接入：技术方案

## 1. 一句话结论

用 [Harbor](https://github.com/harbor-framework/harbor) 框架在 [Terminal-Bench 2.0](https://www.tbench.ai/)（89 道真实命令行任务）上跑 Mako：做法是把**静态编译的 `mako` 二进制**上传进每道题的 Docker 容器，用无人值守的 `mako run --allow-write --allow-shell` 执行题目说明，最后由题目自带的测试脚本判分。云端会话的网络只能经过一个只支持 `CONNECT` 的出口代理，所以另外加了一层 compose overlay 和一个宿主上的小代理（`http_shim.py`），让每道题的容器在自己独立的网络里也能联网。

## 2. 要解决的问题

- **要有客观分数**：之前的验收都是我们自己写的 PTY 脚本和模拟模型，只能证明“功能按设计工作”，证明不了“真实模型加 Mako 能不能把活干完”。Terminal-Bench 是业界常用的 agent 基准：每道题给一个容器和一段自然语言任务，agent 做完后跑 pytest，通过记 1 分，否则记 0 分。
- **Mako 要能跑在任意容器里**：题目镜像有 Debian、Ubuntu，也有各种 Python 和 R 镜像，glibc 版本不一样，有的连 curl 都没装。不能指望在容器里装 Rust 编译，也不能依赖动态链接库。
- **云端网络受限**：云端会话的所有出站流量都要经过 `127.0.0.1:<端口>` 的代理。这个代理会重新签发 TLS 证书（容器默认不信任这个 CA），只支持 `CONNECT` 隧道（明文 `GET http://...` 会返回 405），而且端口在每次会话重启后都会变。题目的测试脚本又一定会执行 `apt-get update`（明文 HTTP）和 `curl https://astral.sh/uv/.../install.sh`。

## 3. 架构与数据流

```
宿主（云端会话）
 ├─ harbor run ──(compose)──► 题目容器 main（独立 bridge 网络，extra_hosts: host.docker.internal → 宿主网关）
 │      │                       ├─ /usr/local/bin/mako  ← MakoAgent.setup 上传
 │      │                       ├─ /etc/mako-eval.toml  ← 评测配置
 │      │                       ├─ /etc/ssl/certs/ca-certificates.crt ← 代理 CA（只读挂载）
 │      │                       └─ /logs/agent/{mako.json,mako.stderr,session.json}
 │      │
 │      └─ MakoAgent.run: bash -lc "mako ... run - < instruction > /logs/agent/mako.json"
 │                 容器内 http(s)_proxy = http://host.docker.internal:3128
 ├─ http_shim.py 0.0.0.0:3128（只放行本机和 172.16.0.0/12）◄─┘
 │      ├─ CONNECT host:443 → 原样转给出口代理
 │      └─ GET http://host/path（apt）→ 改写成经出口代理 CONNECT host:443 的 HTTPS 请求
 └─ 出口代理 127.0.0.1:$PORT ──► token-plan.maas.qianwenaiapi.com、pypi、github 等
```

一道题的时序：

1. Harbor 拉取镜像 `alexgshaw/<题目>:20251031`，用 `docker compose` 起容器；`--extra-docker-compose` 叠加 `proxy-overlay.yaml`（`host-gateway`、代理环境变量、CA）。
2. `MakoAgent.setup` 上传二进制和配置，`chmod 755`。
3. `MakoAgent.run` 把题目说明写成文件上传，通过 stdin 交给 `mako run -`（避免说明出现在命令行和进程列表里），key 只通过 `exec` 的 env 传进去，不写进任何文件。
4. Mako 在题目镜像的 `WORKDIR`（通常是 `/app`）里工作，直到模型不再调用工具、达到 `--max-steps`，或者被 Harbor 的题目超时杀掉。
5. Harbor 上传 `tests/` 并执行 `test.sh`，结果写进 `/logs/verifier/reward.txt`。
6. `MakoAgent._populate` 读取 `mako.json` 里每轮的 `usage`，累加出输入、输出和缓存命中的 token 数，写进 Harbor 的 `AgentContext`，最后汇总到 `result.json`。

## 4. 关键代码路径

| 文件 | 作用 |
|---|---|
| `scripts/terminal-bench/mako_agent.py` → `MakoAgent` | Harbor 的 `BaseAgent` 子类。`setup()` 上传二进制和配置；`run()` 拼出 `mako run` 命令；`_populate()` 解析 `--json` 输出里的 `usage` 列表 |
| `scripts/terminal-bench/run.sh` | 一键运行：按当前 `$HTTPS_PROXY` 渲染 overlay，按需启动 `http_shim.py`，再调用 `harbor run` |
| `scripts/terminal-bench/proxy-overlay.yaml` | compose overlay：`extra_hosts: host.docker.internal:host-gateway`，`http(s)_proxy=http://host.docker.internal:3128`，把 CA 挂到 `/etc/ssl/certs/ca-certificates.crt`，并设置 `SSL_CERT_FILE`、`REQUESTS_CA_BUNDLE`、`PIP_CERT`、`UV_NATIVE_TLS` 等 |
| `scripts/terminal-bench/http_shim.py` | asyncio 写的小代理，监听 `0.0.0.0:3128`，但只接受本机和 Docker 网桥（172.16.0.0/12）的连接。`CONNECT` 原样转给出口代理；明文 `GET http://host/path` 先向出口代理发 `CONNECT host:443`，再做 `start_tls`（校验 CA），最后用 `Connection: close` 转发 |
| `scripts/terminal-bench/mako-token-plan.toml` | 评测配置：`default_provider = "qwen-token-plan"`、`max_steps = 200`、`timeout_secs = 600` |
| `scripts/terminal-bench/mock_llm.py` + `mako-mock.toml` | 不花 token 的链路自检：模拟模型先调一次 `run_command`，再回答 done |

静态二进制的构建方式：

```bash
sudo apt-get install -y musl-tools
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl -p mako
```

## 5. 设计决策与取舍

- **上传静态二进制，而不是在容器里安装**。Harbor 自带的 agent（claude-code、codex、aider）大多用 `BaseInstalledAgent`，在容器里执行安装脚本。Mako 还没有 Linux 的一行安装源可用，在容器里编译 Rust 又要好几分钟，而且依赖网络。musl 静态链接的二进制在任何 x86_64 Linux 镜像上都能直接运行，`setup` 只要不到 1 秒。代价是 musl 的内存分配器比 glibc 慢一些，但 agent 的时间几乎全花在等模型和跑命令上，这点差别可以忽略。
- **直接继承 `BaseAgent`，不用 `BaseInstalledAgent`**：后者还要求实现模型连接解析、版本探测、轨迹转换等接口，这些功能我们暂时用不上。
- **每道题保留独立网络，经宿主小代理出网；不用 `network_mode: host`**。出口代理只监听 `127.0.0.1`，容器默认的 bridge 网络访问不到它。第一版图省事用了宿主网络，结果全量跑到第 13 题就出了问题：configure-git-webserver 要在容器里起 sshd（22 端口）和 web 服务（8080 端口），测试脚本再用 `git@localhost`、`curl localhost:8080` 去验证。共用宿主网络时，这些端口和别的并发题目、甚至宿主本身是共享的，Mako 明明配好了，测试却拿到 404，属于误判。现在改成让小代理监听 `0.0.0.0`（只放行 Docker 网桥地址），容器通过 `host-gateway` 访问它，每道题的端口互不干扰，和官方的评测环境一致。
- **自己写 http→https 小代理，而不是改题目的 apt 源**：改写 `sources.list` 就得改题目镜像或测试脚本，会破坏基准的可比性。用小代理对题目完全透明。
- **用 stdin 传题目说明**：题目说明可能很长，还带引号和反引号，通过 stdin 传完全不用考虑 shell 转义。
- **Token Plan 的 provider 用内置的 `qwen-token-plan`**（另一个 PR 实现）。这样上下文窗口、思考参数等按官方模型表生效，测的就是用户实际会用的配置。

## 6. 边界与已知限制

- 云端白名单之外的域名（比如 huggingface.co）在容器里也访问不到。需要从这些地方下载模型或数据的题目，会因为环境原因失败，分析时要单独标出来，不能算成 Mako 的问题。
- 宿主只有 4 核 15G，并发 3 左右比较稳。跑全量大约 5 到 6 小时。云端环境重启会杀掉正在跑的 job：重新跑一个只包含未完成题目的新 job 即可（`harbor job resume` 会沿用旧的临时 overlay 文件和旧的代理端口，不能用）。
- Docker Hub 匿名拉取有限流（429 Too Many Requests）。`run.sh` 对 `RuntimeError`（compose 启动失败）最多重试 2 次。
- 每道题的超时由题目自己规定（900 到 3600 秒）。超时后 Harbor 会直接杀掉进程，所以 `mako.json` 可能是空的，这时只能看 `session.json` 来分析。
- 分数受模型影响很大。比较“修复前”和“修复后”时，必须用同一个模型、同一批题目、同样的并发。

## 7. 测试

- `harbor run -a oracle`：用标准答案验证容器联网、测试脚本和判分链路（`log-summary-date-ranges` 得到 1.0）。
- `mock_llm.py` + `mako-mock.toml`：不花 token，验证上传、执行、日志回收和 usage 解析（mock 只执行一条命令，所以得 0 分是预期结果）。
- 真实评测的结果和逐题失败分析见 `docs/articles/` 里的复盘文章。
