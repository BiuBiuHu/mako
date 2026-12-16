# 在 Terminal-Bench 2.0 上评测 Mako

原理、取舍和已知限制见 [技术方案](../../docs/terminal-bench/04-engineering/technical-design.md)。

## 准备

```bash
uv tool install harbor                       # Harbor 评测框架
harbor download terminal-bench@2.0 -o ~/tbench/datasets
sudo apt-get install -y musl-tools
rustup target add x86_64-unknown-linux-musl
CC_x86_64_unknown_linux_musl=musl-gcc cargo build --release --target x86_64-unknown-linux-musl -p mako
```

还需要 Docker，以及宿主机上的模型 key：`ALIYUN_TOKEN_PLAN`（千问 Token Plan，容器里会以 `QIANWEN_TOKEN_PLAN_API_KEY` 传给 Mako）。

## 运行

```bash
# 链路自检（oracle 用标准答案，不调用模型）
TBENCH_DIR=~/tbench harbor run -p ~/tbench/datasets/terminal-bench -i log-summary-date-ranges -a oracle

# 跑指定题目，并发 3
TBENCH_DIR=~/tbench scripts/terminal-bench/run.sh target/x86_64-unknown-linux-musl/release/mako my-job 3 fix-git log-summary-date-ranges

# 跑全部 89 题
TBENCH_DIR=~/tbench scripts/terminal-bench/run.sh target/x86_64-unknown-linux-musl/release/mako full 3
```

- 本机能直接联网时，设置 `PROXY_OVERLAY=` 关掉代理 overlay。
- 在 Claude 云端会话里，`run.sh` 会按当前的 `$HTTPS_PROXY` 渲染 `proxy-overlay.yaml`，并自动启动 `http_shim.py`。
- 结果在 `$TBENCH_DIR/jobs/<job>/`：每道题的 `agent/mako.json`（最终回答和 usage）、`agent/mako.stderr`（工具调用记录）、`agent/session.json`（完整对话）、`verifier/`（测试输出）。用 `harbor view $TBENCH_DIR/jobs` 可以在浏览器里查看。
