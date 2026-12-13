#!/bin/sh
# Release bootstrap: curl/tar are not build tools; no Rust, Cargo or Python is used.
set -eu
MAKO_VERSION=${MAKO_VERSION:-${HAN_AGENT_VERSION:-latest}}
MAKO_INSTALL_DIR=${MAKO_INSTALL_DIR:-${HAN_AGENT_INSTALL_DIR:-"$HOME/.local/bin"}}
repo=BiuBiuHu/mako
fail() { echo "安装失败：$*" >&2; exit 1; }
case "$MAKO_VERSION" in
  latest) release_path=latest/download; release_tag= ;;
  *) release_tag=v${MAKO_VERSION#v}
     printf '%s\n' "$release_tag" | LC_ALL=C grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail '版本须为 0.4.0 形式'
     release_path=download/$release_tag ;;
esac
case "$(uname -s)/$(uname -m)" in
  Darwin/arm64) target=aarch64-apple-darwin ;;
  *) fail '当前发行版仅支持 macOS Apple Silicon；请在原生 arm64 终端中安装' ;;
esac
command -v curl >/dev/null || fail '需要 curl'
if command -v sha256sum >/dev/null; then hash_tool=sha256sum
elif command -v shasum >/dev/null; then hash_tool=shasum
else fail '需要 sha256sum 或 shasum'; fi
mkdir -p "$MAKO_INSTALL_DIR"
[ ! -L "$MAKO_INSTALL_DIR/mako" ] || fail '目标是符号链接，请改用其他安装目录'
stage=$(mktemp -d "$MAKO_INSTALL_DIR/.mako-install.XXXXXXXX")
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
asset=mako-$target.bin
fetch SHA256SUMS
fetch "$asset"
expected=$(awk -v name="$asset" '$2 == name && NF == 2 {print $1}' "$stage/SHA256SUMS")
[ "${#expected}" -eq 64 ] || fail '摘要缺失或重复'
case "$expected" in *[!0-9a-fA-F]*) fail '摘要无效';; esac
if [ "$hash_tool" = sha256sum ]; then actual=$(sha256sum "$stage/$asset" | awk '{print $1}')
else actual=$(shasum -a 256 "$stage/$asset" | awk '{print $1}'); fi
[ "$actual" = "$expected" ] || fail 'SHA-256 不匹配，旧程序保持不变'
# Standalone bootstrap: keep in sync with scripts/mako.requirement.
requirement='identifier "io.github.biubiuhu.mako" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = "34FC22LBT5"'
case "$release_tag:$actual" in
  v0.4.0:59b810baec618e07e8bb447de10404125b1c79288d56aae0fc8d0e6dd6f39b8e) echo "已核对历史版本 0.4.0 的固定摘要。" >&2 ;;
  v0.4.1:16e7c054001232757c8f6f2fb176ed7fd1f961523c72b4bd46d9185bab34e3a2) echo "已核对历史版本 0.4.1 的固定摘要。" >&2 ;;
  v0.5.0:529c76eee1522cf5bc8b4f38198580d77ae371eb6f27802fd36a4385b75ddb36) echo "已核对历史版本 0.5.0 的固定摘要。" >&2 ;;
  v0.5.1:6fbad4edbd6ef7d5df307fd999d06eaf83cb6056b3457c712b57d43a60fb401f) echo "已核对历史版本 0.5.1 的固定摘要。" >&2 ;;
  *) /usr/bin/codesign --verify --strict -R="$requirement" "$stage/$asset" || fail 'Mako 开发者签名验证失败，未运行下载的程序' ;;
esac
chmod 755 "$stage/$asset"
installed_version=$("$stage/$asset" --version) || fail '程序无法运行，请检查 macOS 版本；旧程序保持不变'
case "$installed_version" in 'mako '[0-9]*.[0-9]*.[0-9]*) ;; *) fail '包中的程序无效';; esac
if [ -n "$release_tag" ]; then
  [ "$installed_version" = "mako ${release_tag#v}" ] || fail '程序版本与下载版本不符'
fi
mv -f "$stage/$asset" "$MAKO_INSTALL_DIR/mako"
printf '已安装 %s → %s/mako\n' "$installed_version" "$MAKO_INSTALL_DIR"
case ":$PATH:" in *":$MAKO_INSTALL_DIR:"*) ;; *)
  if [ "${MAKO_NO_MODIFY_PATH:-${HAN_AGENT_NO_MODIFY_PATH:-0}}" != 1 ] && [ "$MAKO_INSTALL_DIR" = "$HOME/.local/bin" ]; then
    case "${SHELL:-}" in */zsh) profile=$HOME/.zshrc ;; */bash) profile=$HOME/.bashrc ;; *) profile=$HOME/.profile ;; esac
    line='export PATH="$HOME/.local/bin:$PATH"'
    if ! grep -Fqx "$line" "$profile" 2>/dev/null; then printf '\n# Mako\n%s\n' "$line" >> "$profile"; fi
    printf '已配置 %s；新终端生效。\n' "$profile"
  fi
  printf '当前终端可执行：export PATH="%s:$PATH"\n' "$MAKO_INSTALL_DIR"
;; esac
printf '启动：mako\n升级：mako update\n检查：mako update --check\n'
