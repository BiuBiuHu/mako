#!/bin/sh
# Prepare a frozen release locally; uploading is a separate, explicit operation.
set -eu
case "$#:${1:-}" in
  0:|1:--notarize) ;;
  *) echo "用法：$0 [--notarize]" >&2; exit 1 ;;
esac
agent_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$agent_root"
fail() { echo "打包失败：$*" >&2; exit 1; }
[ "$(uname -s)/$(uname -m)" = Darwin/arm64 ] || fail '仅支持 macOS Apple Silicon 原生终端'
export MACOSX_DEPLOYMENT_TARGET=11.0
[ -z "${CARGO_BUILD_TARGET:-}" ] || [ "$CARGO_BUILD_TARGET" = aarch64-apple-darwin ] || fail 'CARGO_BUILD_TARGET 必须为空或 aarch64-apple-darwin'
# build.sh reads the host target directory; do not inherit a cross-build override.
unset CARGO_BUILD_TARGET
agent_host=$(rustc -vV | sed -n 's/^host: //p')
[ "$agent_host" = aarch64-apple-darwin ] || fail '需要原生 aarch64 Rust 工具链'
[ -z "$(git status --porcelain)" ] || fail '请先提交候选源码（包括待发布文档），确保 manifest 对应准确提交'
agent_commit=$(git rev-parse HEAD)
agent_version=$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' Cargo.toml | head -1)
agent_output="$agent_root/dist/release-$agent_version"
[ ! -e "$agent_output" ] || fail "输出目录已存在：$agent_output；请先核对已有候选"
cargo fmt --all --check
cargo clippy --workspace --locked --all-targets -- -D warnings
cargo test --workspace --locked
MAKO_SIGN=1 ./scripts/build.sh
[ "$(dist/mako --version)" = "mako $agent_version" ] || fail '构建版本不符'
python3 scripts/test_distribution.py --binary dist/mako
[ "$(git rev-parse HEAD)" = "$agent_commit" ] && [ -z "$(git status --porcelain)" ] || fail '验证期间源码发生变化，请重新冻结候选'
agent_stage=$(mktemp -d "$agent_root/dist/.release.XXXXXXXX")
trap 'rm -rf "$agent_stage"' EXIT HUP INT TERM
python3 scripts/package_release.py --binary dist/mako --target aarch64-apple-darwin --version "$agent_version" --commit "$agent_commit" --output "$agent_stage"
python3 scripts/package_release.py --finalize --version "$agent_version" --commit "$agent_commit" --output "$agent_stage"
python3 scripts/verify_release.py --directory "$agent_stage" --version "$agent_version" --commit "$agent_commit" --target aarch64-apple-darwin --installed dist/mako
if [ "${1:-}" = --notarize ]; then
    python3 scripts/notarize_macos.py --binary "$agent_stage/mako-aarch64-apple-darwin.bin" \
        --receipt "$agent_root/work/release-$agent_version/notarization-$agent_commit.json"
fi
mv "$agent_stage" "$agent_output"
printf '本地发布包已生成：%s\n源码提交：%s\n尚未上传 GitHub 或公开发布。\n' "$agent_output" "$agent_commit"
