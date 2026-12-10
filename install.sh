#!/bin/sh
# Release bootstrap: curl/tar are not build tools; no Rust, Cargo or Python is used.
set -eu
HAN_AGENT_VERSION=${HAN_AGENT_VERSION:-latest}
HAN_AGENT_INSTALL_DIR=${HAN_AGENT_INSTALL_DIR:-"$HOME/.local/bin"}
repo=BiuBiuHu/codingAgent
fail() { echo "安装失败：$*" >&2; exit 1; }
case "$HAN_AGENT_VERSION" in
  latest) release_path=latest/download; release_tag= ;;
  *) release_tag=v${HAN_AGENT_VERSION#v}
     printf '%s\n' "$release_tag" | LC_ALL=C grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail '版本须为 0.4.0 形式'
     release_path=download/$release_tag ;;
esac
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64) target=aarch64-apple-darwin ;;
  Darwin/x86_64) target=x86_64-apple-darwin ;;
  Linux/x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux/aarch64|Linux/arm64) target=aarch64-unknown-linux-gnu ;;
  *) fail '不支持的平台；请查看 Release 平台列表' ;;
esac
command -v curl >/dev/null || fail '需要 curl'
if command -v sha256sum >/dev/null; then hash_tool=sha256sum
elif command -v shasum >/dev/null; then hash_tool=shasum
else fail '需要 sha256sum 或 shasum'; fi
mkdir -p "$HAN_AGENT_INSTALL_DIR"
[ ! -L "$HAN_AGENT_INSTALL_DIR/han-agent" ] || fail '目标是符号链接，请改用其他安装目录'
stage=$(mktemp -d "$HAN_AGENT_INSTALL_DIR/.han-agent-install.XXXXXXXX")
trap 'rm -rf "$stage"' EXIT HUP INT TERM
fetch() {
  fetch_name=$1
  # Anonymous public download first; private repositories require an authorized gh.
  if curl --proto '=https' --tlsv1.2 -fsSL --connect-timeout 15 --max-time 180 \
      "https://github.com/$repo/releases/$release_path/$fetch_name" -o "$stage/$fetch_name" 2>"$stage/curl-error"; then return; fi
  if command -v gh >/dev/null; then
    if [ -n "$release_tag" ]; then
      gh release download "$release_tag" --repo "$repo" --pattern "$fetch_name" --output "$stage/$fetch_name" --clobber && return
    else
      gh release download --repo "$repo" --pattern "$fetch_name" --output "$stage/$fetch_name" --clobber && return
    fi
  fi
  fail '无法下载。私有仓库需要先安装 GitHub CLI 并 gh auth login，或在浏览器下载包；公开仓库请检查网络/版本'
}
asset=han-agent-$target.bin
fetch SHA256SUMS
fetch "$asset"
expected=$(awk -v name="$asset" '$2 == name && NF == 2 {print $1}' "$stage/SHA256SUMS")
[ "${#expected}" -eq 64 ] || fail '摘要缺失或重复'
case "$expected" in *[!0-9a-fA-F]*) fail '摘要无效';; esac
if [ "$hash_tool" = sha256sum ]; then actual=$(sha256sum "$stage/$asset" | awk '{print $1}')
else actual=$(shasum -a 256 "$stage/$asset" | awk '{print $1}'); fi
[ "$actual" = "$expected" ] || fail 'SHA-256 不匹配，旧程序保持不变'
chmod 755 "$stage/$asset"
installed_version=$("$stage/$asset" --version) || fail '程序无法运行，请检查操作系统版本和 glibc；旧程序保持不变'
case "$installed_version" in 'han-agent '[0-9]*.[0-9]*.[0-9]*) ;; *) fail '包中的程序无效';; esac
if [ -n "$release_tag" ]; then
  [ "$installed_version" = "han-agent ${release_tag#v}" ] || fail '程序版本与下载版本不符'
fi
mv -f "$stage/$asset" "$HAN_AGENT_INSTALL_DIR/han-agent"
printf '已安装 %s → %s/han-agent\n' "$installed_version" "$HAN_AGENT_INSTALL_DIR"
case ":$PATH:" in *":$HAN_AGENT_INSTALL_DIR:"*) ;; *)
  if [ "${HAN_AGENT_NO_MODIFY_PATH:-0}" != 1 ] && [ "$HAN_AGENT_INSTALL_DIR" = "$HOME/.local/bin" ]; then
    case "${SHELL:-}" in */zsh) profile=$HOME/.zshrc ;; */bash) profile=$HOME/.bashrc ;; *) profile=$HOME/.profile ;; esac
    line='export PATH="$HOME/.local/bin:$PATH"'
    if ! grep -Fqx "$line" "$profile" 2>/dev/null; then printf '\n# Han Agent\n%s\n' "$line" >> "$profile"; fi
    printf '已配置 %s；新终端生效。\n' "$profile"
  fi
  printf '当前终端可执行：export PATH="%s:$PATH"\n' "$HAN_AGENT_INSTALL_DIR"
;; esac
printf '启动：han-agent\n升级：han-agent update\n检查：han-agent update --check\n'
