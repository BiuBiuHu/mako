#!/bin/sh
# A stable Developer ID requirement lets Keychain recognize successive Mako builds.
set -eu
export LC_ALL=C
fail() { echo "Mako 签名检查失败：$*" >&2; exit 1; }
[ "$#" -eq 2 ] || fail "用法：$0 sign|verify 程序路径"
binary=$2
[ -f "$binary" ] && [ ! -L "$binary" ] || fail '需要普通文件'
team=34FC22LBT5
identifier=io.github.biubiuhu.mako
case "$1" in
    sign)
        set --
        if [ -n "${MAKO_SIGN_KEYCHAIN:-}" ]; then
            set -- "$MAKO_SIGN_KEYCHAIN"
        fi
        identity=${MAKO_SIGN_IDENTITY:-}
        if [ -z "$identity" ]; then
            identity=$(/usr/bin/security find-identity -v -p codesigning "$@" |
                awk -v team="($team)\"" '/"Developer ID Application: / && $NF == team {print $2}')
            [ "${#identity}" -eq 40 ] || fail '找不到唯一有效的 Developer ID Application 证书，请用 MAKO_SIGN_IDENTITY 指定证书指纹'
        fi
        if [ "$#" -eq 1 ]; then set -- --keychain "$1"; fi
        /usr/bin/codesign --force --sign "$identity" --identifier "$identifier" \
            --options runtime --timestamp "$@" "$binary"
        ;;
    verify) ;;
    *) fail "未知操作：$1" ;;
esac
# Require Apple's Developer ID CA and Application leaf, not just a matching name.
requirement="identifier \"$identifier\" and anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] and certificate leaf[field.1.2.840.113635.100.6.1.13] and certificate leaf[subject.OU] = \"$team\""
/usr/bin/codesign --verify --strict -R="$requirement" "$binary" || fail '无效签名、证书团队或程序标识不符'
details=$(/usr/bin/codesign -d --verbose=4 -r- "$binary" 2>&1)
printf '%s\n' "$details" | grep -Eq '^CodeDirectory .*flags=.*[(,]runtime[,)]' || fail '未开启 Hardened Runtime'
printf '%s\n' "$details" | grep -Eq '^Timestamp=.+' || fail '缺少 Apple 安全时间戳'
# No build-specific cdhash / certificate pin in the designated requirement.
dr=$(printf '%s\n' "$details" | sed -n 's/^designated => //p')
expected=$(/usr/bin/csreq -r="$requirement" -t)
[ "$dr" = "$expected" ] || fail "跨版本身份要求不匹配：$dr"
echo "Developer ID 验证通过：$identifier ($team)"
