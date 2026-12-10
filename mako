#!/bin/sh
# User entry point: execute the packaged binary, never run Cargo at startup.
set -eu
agent_root=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
agent_binary="$agent_root/dist/mako"
if [ ! -x "$agent_binary" ]; then
  echo '尚未构建可执行文件。请先运行 ./scripts/build.sh（仅首次或更新代码后需要）。' >&2
  exit 1
fi
if [ "$#" -eq 0 ]; then set -- tui; fi
exec "$agent_binary" "$@"
