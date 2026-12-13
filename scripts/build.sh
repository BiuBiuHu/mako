#!/bin/sh
set -eu
agent_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$agent_root"
cargo build --release --locked -p mako
agent_target=$(cargo metadata --no-deps --format-version 1 --locked | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
mkdir -p dist
candidate=$(mktemp "$agent_root/dist/.mako.XXXXXXXX")
trap 'rm -f "$candidate"' EXIT HUP INT TERM
cp "$agent_target/release/mako" "$candidate"
chmod 755 "$candidate"
if [ "${MAKO_SIGN:-0}" = 1 ]; then
    ./scripts/macos_sign.sh sign "$candidate"
fi
mv "$candidate" dist/mako
echo '构建完成。直接运行 ./mako 启动 TUI，启动时不会调用 Cargo。'
