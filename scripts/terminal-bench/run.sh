#!/bin/bash
# 用 Harbor 在 Terminal-Bench 2.0 上跑 Mako。
# 用法: run.sh <mako 静态二进制> <job 名> <并发数> [题目名...]
#   不给题目名时跑全部 89 题。
# 环境变量:
#   TBENCH_DIR   数据集和结果目录（默认 ~/tbench；数据集用 harbor download terminal-bench@2.0 -o $TBENCH_DIR/datasets 下载）
#   MAKO_EVAL_CONFIG  Mako 配置（默认同目录 mako-token-plan.toml）
#   ALIYUN_TOKEN_PLAN 模型 key（宿主机上），容器里会以 QIANWEN_TOKEN_PLAN_API_KEY 传给 Mako
#   PROXY_OVERLAY 额外的 docker compose overlay（云端代理环境用 proxy-overlay.yaml，本机直连可置空）
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=$(realpath "$1"); NAME=$2; N=$3; shift 3
TBENCH_DIR=${TBENCH_DIR:-$HOME/tbench}
CONFIG=${MAKO_EVAL_CONFIG:-$HERE/mako-token-plan.toml}
OVERLAY=${PROXY_OVERLAY-$HERE/proxy-overlay.yaml}
export HARBOR_TELEMETRY_DISABLED=1 DO_NOT_TRACK=1 PYTHONPATH=$HERE
INC=(); for t in "$@"; do INC+=(-i "$t"); done
EXTRA=()
if [ -n "$OVERLAY" ]; then
  # 云端会话的代理端口在每次会话重启后都会变，所以每次运行时按当前 $HTTPS_PROXY 渲染 overlay
  export CCR_PROXY=${HTTPS_PROXY:?需要 HTTPS_PROXY}
  RENDERED=$(mktemp --suffix=.yaml); sed "s|\${CCR_PROXY}|$CCR_PROXY|g" "$OVERLAY" > "$RENDERED"
  EXTRA=(--extra-docker-compose "$RENDERED")
  # 容器里的 apt 走明文 HTTP，而出口代理只支持 CONNECT：启动 http->https 转换小代理
  if ! (exec 3<>/dev/tcp/127.0.0.1/3128) 2>/dev/null; then
    nohup python3 -I "$HERE/http_shim.py" 3128 "${CCR_PROXY##*:}" > /tmp/http_shim.log 2>&1 &
    sleep 1
  fi
fi
cd "$TBENCH_DIR"
exec harbor run -p datasets/terminal-bench "${INC[@]}" -n "$N" \
  --agent-import-path mako_agent:MakoAgent \
  --ak binary="$BIN" --ak config="$CONFIG" \
  --ak target_key_env=QIANWEN_TOKEN_PLAN_API_KEY \
  "${EXTRA[@]}" --job-name "$NAME" -o jobs
