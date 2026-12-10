sh -s <<'MONITOR_ENHANCED'
# Linux 增强版引导脚本 (bootstrap 1) -- the custom Linux edition's independent
# first-install trust. KEEP THIS TEXT YOURSELF (a Termius snippet, your notes):
# never take it from the hub, and never from a page the hub shows.
#
# Saving it, once: read it, and compare both fingerprints below with your own
# key-ceremony record. Then record this file's SHA-256 next to them.
#
# Using it: run it as root on the VPS; it asks for the line the panel's
# 「Linux 增强版」 tab shows (monitor-enhanced server=… token=… …). That line is
# only data: it is parsed here, never executed. The release is downloaded,
# its signature checked with the keys below, both files checked against the
# signed manifest, and only then is its installer run -- which checks all of
# it again, installs or switches the agent, and turns exposure collection on
# when it replaces the official agent or installs fresh.
#
# Needs curl, sha256sum and OpenSSL 3 or later (Debian/Ubuntu: apt-get install
# -y curl openssl; Alpine: apk add curl openssl coreutils).
set -eu
umask 077
EDITION=custom-linux
RELEASES=https://github.com/AlanWalkBill123/agent/releases/download
# id, full SHA-256 fingerprint, public key (base64 DER) -- current, then next.
KEYS='
c826f2eb00a37af9 c826f2eb00a37af989a771107b9675b4680e96d3deb7b73ae778b2d3fd724eda MCowBQYDK2VwAyEAIgAmWjNCrDrtWxYAep9NPBAbmaOv5gbCR0EPYviOJJ4=
c3c7c89d2a705685 c3c7c89d2a70568585d3a52cbcc72a070f30711a8a51ef4804abfd9cc4212a25 MCowBQYDK2VwAyEAKKN5xFhm0PoNJ+xpp5yy1qbW8wfM7fgll++lkcKMnRQ=
'
die() {
    echo "monitor-enhanced: $*" >&2
    exit 1
}
[ "$(id -u)" = 0 ] || die "以 root 运行（先 sudo -i）。未做任何更改"
for t in curl openssl sha256sum; do
    command -v "$t" >/dev/null 2>&1 || die "需要 $t（Debian/Ubuntu：apt-get install -y curl openssl；Alpine：apk add curl openssl coreutils）。未做任何更改"
done
case "$(openssl version 2>/dev/null)" in
"OpenSSL "[3-9]* | "OpenSSL "[1-9][0-9]*) ;;
*) die "需要 OpenSSL 3 或更新（本机：$(openssl version 2>/dev/null)）。未做任何更改" ;;
esac

ASK=""
TTY0=""
# Whatever else is in the terminal's input -- the rest of a multi-line paste,
# anything typed meanwhile -- is discarded rather than left for the root shell:
# after the line is read, before and after each question, and on exit
# (including Ctrl-C and termination). It reads until the terminal has been
# quiet for 0.3 s; input arriving after this script has ended reaches the
# shell as usual. The terminal's settings are restored to what they were
# before the prompt, however the script ends.
drain() {
    [ -n "$TTY0" ] || return 0
    stty -icanon -echo min 0 time 3 </dev/tty 2>/dev/null &&
        n=$(cat </dev/tty 2>/dev/null | wc -c | tr -d ' ')
    stty "$TTY0" </dev/tty 2>/dev/null
    [ "${n:-0}" = 0 ] || echo "monitor-enhanced: 丢弃了参数之后粘贴或输入的 $n 字节，未执行" >&2
    n=0
    return 0
}
LINE=${1-}
if [ $# -eq 0 ]; then
    ASK=1
    TTY0=$(stty -g </dev/tty 2>/dev/null || true)
    printf '%s\n> ' '粘贴面板「Linux 增强版」页的安装参数（monitor-enhanced …），回车：' >/dev/tty
    IFS= read -r LINE </dev/tty || die "没有读到参数"
    trap 'drain' EXIT
    trap 'exit 1' HUP INT TERM
    drain
fi
# Words only: no globbing, no expansion of anything in the line.
set -f
# shellcheck disable=SC2086
set -- $LINE
[ "${1-}" = monitor-enhanced ] || die "这不是「Linux 增强版」的安装参数。未做任何更改"
shift
SERVER="" TOKEN="" SOURCE=hub VERSION="" INTERVAL="" IFACE="" IFACE_SET="" DRY="" REPLACE=""
for w in "$@"; do
    case "$w" in
    server=*) SERVER=${w#server=} ;;
    token=*) TOKEN=${w#token=} ;;
    source=*) SOURCE=${w#source=} ;;
    version=*) VERSION=${w#version=} ;;
    interval=*) INTERVAL=${w#interval=} ;;
    iface=*) IFACE=${w#iface=}; IFACE_SET=1 ;;
    dry-run) DRY=1 ;;
    replace-token) REPLACE=1 ;;
    *) die "不认识的参数：$w。未做任何更改" ;;
    esac
done
SERVER=${SERVER%/}
echo "$SERVER" | grep -Eqx 'https?://[A-Za-z0-9.-]+(:[0-9]{1,5})?|https?://\[[0-9A-Fa-f:.]+\](:[0-9]{1,5})?' ||
    die "server 不是 hub 地址：$SERVER"
# A plain class and a length test: BusyBox grep refuses bounds above 255.
echo "$TOKEN" | grep -Eqx '[A-Za-z0-9_-]+' && [ "${#TOKEN}" -ge 8 ] && [ "${#TOKEN}" -le 256 ] || die "token 无效"
echo "$VERSION" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+' || die "version 无效：$VERSION"
case "$SOURCE" in
hub) BASE="$SERVER/agent/custom" ;;
github) BASE="$RELEASES/custom-linux-v$VERSION" ;;
*) die "source 只能是 hub 或 github" ;;
esac
[ -z "$INTERVAL" ] || { echo "$INTERVAL" | grep -Eqx '[0-9]{1,4}' && [ "$INTERVAL" -ge 1 ] && [ "$INTERVAL" -le 3600 ]; } ||
    die "interval 应为 1–3600"
case ",$IFACE," in *[!A-Za-z0-9._,-]* | *,-,* | *,--*) die "iface 无效：$IFACE" ;; esac

# A machine already holding another node's token is moved only when you say so.
CUR=$(sed -n 's/^MONITOR_TOKEN=//p' /opt/monitor/agent.env 2>/dev/null | tail -n 1)
if [ -n "$CUR" ] && [ "$CUR" != "$TOKEN" ] && [ -z "$REPLACE" ]; then
    [ -n "$ASK" ] || die "本机已持有另一个节点凭证；确认改用新凭证时在参数末尾加 replace-token。未做任何更改"
    printf '%s\n%s' "本机已用另一个节点凭证（…${CUR#"${CUR%????}"}）连接 hub。" \
        '只有在面板刚换发了这个节点的凭证、或确定要把本机改为该节点时才继续。输入 yes 继续：' >/dev/tty
    drain
    IFS= read -r ans </dev/tty || ans=""
    drain
    [ "$ans" = yes ] || die "已取消，未做任何更改"
    REPLACE=1
fi

case "$(uname -m)" in
x86_64 | amd64) ARCH=x86_64 ;;
aarch64 | arm64) ARCH=aarch64 ;;
*) die "不支持的架构 $(uname -m)" ;;
esac
M=monitor-agent-custom-$ARCH.manifest
B=monitor-agent-custom-$ARCH-unknown-linux-musl
D=$(mktemp -d)
# The directory holds the node token for the installer: removed on every
# exit, including Ctrl-C and termination (dash runs no EXIT trap for those
# unless they are turned into an exit).
trap 'rm -rf "$D"; drain' EXIT
trap 'exit 1' HUP INT TERM
echo "下载 Linux 增强版 $VERSION（$ARCH）：$BASE"
for f in "$M" "$M.sig" "$B" install-custom.sh; do
    curl -fsSL --connect-timeout 20 --max-time 300 --retry 2 -o "$D/$f" "$BASE/$f" ||
        die "下载 $f 失败（$BASE）。未做任何更改"
done

field() { sed -n "s/^$1 //p" "$D/$M"; }
# The canonical layout, line by line: ten lines, one binary entry for this
# machine, then one installer entry; no duplicate, missing or extra line.
awk -v b="$B" '
    { n++; split($0, w, " ") }
    n == 1 && $0 != "monitor-agent-manifest 1" { bad = 1 }
    n == 2 && w[1] != "name" { bad = 1 }
    n == 3 && w[1] != "edition" { bad = 1 }
    n == 4 && w[1] != "version" { bad = 1 }
    n == 5 && w[1] != "arch" { bad = 1 }
    n == 6 && !(w[1] == "file" && w[2] == b && NF == 4) { bad = 1 }
    n == 7 && !(w[1] == "file" && w[2] == "install-custom.sh" && NF == 4) { bad = 1 }
    n == 8 && w[1] != "commit" { bad = 1 }
    n == 9 && w[1] != "built" { bad = 1 }
    n == 10 && w[1] != "key" { bad = 1 }
    END { exit (bad || n != 10) }' "$D/$M" || die "清单格式不符（必须恰好一个程序条目和一个安装器条目）。拒绝，未做任何更改"
[ "$(field name)" = monitor-agent-custom ] && [ "$(field edition)" = "$EDITION" ] &&
    [ "$(field arch)" = "$ARCH" ] && [ "$(field version)" = "$VERSION" ] ||
    die "清单不符：$(field name) $(field edition) $(field version) $(field arch)，期望 $EDITION $VERSION $ARCH。未做任何更改"
ID=$(field key)
K=$(printf '%s\n' "$KEYS" | awk -v id="$ID" '$1 == id')
[ -n "$K" ] || die "这个发布用密钥 $ID 签名，它不在你保存的引导脚本里。拒绝，未做任何更改"
# shellcheck disable=SC2086
set -- $K
FP=$2
printf -- '-----BEGIN PUBLIC KEY-----\n%s\n-----END PUBLIC KEY-----\n' "$3" >"$D/release.pem"
[ "$(openssl pkey -pubin -in "$D/release.pem" -outform DER 2>/dev/null | tail -c 32 | sha256sum | cut -d' ' -f1)" = "$FP" ] ||
    die "引导脚本里的密钥与它的指纹不一致：这份脚本被改动过。拒绝"
openssl pkeyutl -verify -pubin -inkey "$D/release.pem" -rawin -in "$D/$M" -sigfile "$D/$M.sig" >/dev/null 2>&1 ||
    die "签名校验失败。拒绝，未做任何更改"
sed -n 's/^file //p' "$D/$M" >"$D/files"
n=0
while read -r name size hash; do
    case "$name" in "$B" | install-custom.sh) ;; *) die "清单列出了意外的文件 $name" ;; esac
    [ "$(wc -c <"$D/$name" | tr -d ' ')" = "$size" ] && [ "$(sha256sum "$D/$name" | cut -d' ' -f1)" = "$hash" ] ||
        die "$name 与签名清单不符。拒绝，未做任何更改"
    n=$((n + 1))
done <"$D/files"
[ "$n" = 2 ] || die "清单应列出 2 个文件，实际 $n 个"
# An installed custom edition verifies the release too, with its own
# compiled-in keys and downgrade rule, before anything downloaded runs: an
# old bootstrap cannot overrule a key the installed agent no longer trusts.
if /opt/monitor/monitor-agent version 2>/dev/null | grep -q '(custom-linux'; then
    /opt/monitor/monitor-agent verify-release "$D/$M" >/dev/null ||
        die "本机已安装的增强版 agent 拒绝了这个发布（见上）。拒绝，未做任何更改"
    echo "本机已安装的增强版 agent 也已校验此发布"
fi
echo "签名（密钥 $ID）与两个文件均已校验；运行已校验的安装器"

printf '%s\n' "$TOKEN" >"$D/token"
set -- --bundle "$D" --first-install --trust-key "$D/release.pem" --fingerprint "$FP" --server "$SERVER" --token-file "$D/token"
[ -z "$INTERVAL" ] || set -- "$@" --interval "$INTERVAL"
[ -z "$IFACE_SET" ] || set -- "$@" --iface "$IFACE"
[ -z "$REPLACE" ] || set -- "$@" --replace-token
[ -z "$DRY" ] || set -- "$@" --dry-run
rc=0
# No input: this script arrives on standard input, which is not the installer's.
sh "$D/install-custom.sh" "$@" </dev/null || rc=$?
exit "$rc"
MONITOR_ENHANCED
