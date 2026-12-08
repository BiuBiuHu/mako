#!/bin/sh
set -eu
agent_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$agent_root"
cargo build --release --locked -p han-agent
agent_target=$(cargo metadata --no-deps --format-version 1 --locked | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
mkdir -p dist
cp "$agent_target/release/han-agent" dist/han-agent.next
chmod +x dist/han-agent.next
mv dist/han-agent.next dist/han-agent
echo '构建完成。直接运行 ./han-agent 启动 TUI，启动时不会调用 Cargo。'
