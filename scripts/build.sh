#!/bin/sh
set -eu
agent_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$agent_root"
cargo build --release --locked -p mako
agent_target=$(cargo metadata --no-deps --format-version 1 --locked | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
mkdir -p dist
cp "$agent_target/release/mako" dist/mako.next
chmod +x dist/mako.next
mv dist/mako.next dist/mako
echo '构建完成。直接运行 ./mako 启动 TUI，启动时不会调用 Cargo。'
