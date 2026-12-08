#!/bin/sh
# Enhanced fork: the custom Linux edition's install path, end to end, as root
# on a disposable machine (custom-ci only; it installs a service and opens
# test listeners). Throwaway keys only: nothing here can sign a real release.
#
#   test-edition.sh WORK
#
# WORK holds:
#   v1/ v2/      test-key builds reporting 1.3.0.1 and 1.3.0.2 (the binary only)
#   prod         a production-key build (custom/keys/release.keys)
#   official     the official agent binary
#   install.sh   the official hub's installer
#   key.pem pub.pem other.pem otherpub.pem   two throwaway Ed25519 key pairs
#
# Every refusal must leave the installed binary byte-identical and running.
set -eu
W=$(cd "$1" && pwd)
HERE=$(cd "$(dirname "$0")" && pwd)
ARCH=$(uname -m)
[ "$ARCH" = arm64 ] && ARCH=aarch64
NAME=monitor-agent-custom
BIN=/opt/monitor/monitor-agent
ENVF=/opt/monitor/agent.env
EDITION=custom-linux-test
COMMIT=0123456789abcdef0123456789abcdef01234567
if [ -d /run/systemd/system ]; then INIT=systemd; SVC=/etc/systemd/system/monitor-agent.service; else INIT=openrc; SVC=/etc/init.d/monitor-agent; fi

pass() { echo "PASS  $*"; }
fail() {
	echo "FAIL  $*" >&2
	exit 1
}
running() {
	if [ "$INIT" = systemd ]; then systemctl is-active --quiet monitor-agent; else pidof monitor-agent >/dev/null; fi
}

# bundle DIR FROM [edition] [key] [arch-claimed] [key-claimed]: a release as
# custom-linux-build makes it, signed as the owner would, of the binary in
# W/FROM. The manifest names the signing key unless another is claimed.
bundle() {
	d=$W/$1
	rm -rf "$d"
	mkdir -p "$d"
	arch=${5:-$ARCH}
	cp "$W/$2/$NAME-$ARCH-unknown-linux-musl" "$d/$NAME-$arch-unknown-linux-musl"
	sed "s/^EDITION_EXPECTED=.*/EDITION_EXPECTED=\"$EDITION\"/" "$HERE/install-custom.sh" >"$d/install-custom.sh"
	version=$("$W/$2/$NAME-$ARCH-unknown-linux-musl" version | sed -n 's/^monitor-agent \([0-9.]*\) .*/\1/p')
	key=${4:-key}
	pubkey=pub
	[ "$key" = key ] || pubkey=otherpub
	[ -z "${6:-}" ] || pubkey=$6
	"$HERE/release.sh" manifest "$d" "$arch" "$version" "$COMMIT" 2026-12-08T00:00:00Z \
		"$("$HERE/release.sh" key-id "$W/$pubkey.pem")" "${3:-$EDITION}"
	openssl pkeyutl -sign -inkey "$W/$key.pem" -rawin -in "$d/$NAME-$arch.manifest" -out "$d/$NAME-$arch.manifest.sig"
}

# refused DESCRIPTION COMMAND…: must fail, and change nothing.
refused() {
	what=$1
	shift
	before=$(sha256sum "$BIN" | cut -d' ' -f1)
	if "$@" >"$W/out" 2>&1; then
		cat "$W/out"
		fail "accepted: $what"
	fi
	[ "$(sha256sum "$BIN" | cut -d' ' -f1)" = "$before" ] || fail "binary changed after refusing: $what"
	running || fail "agent not running after refusing: $what"
	pass "refused: $what -- $(tail -n 1 "$W/out")"
}

version_is() {
	got=$("$BIN" version 2>/dev/null | sed -n 's/^monitor-agent \([0-9.]*\) (\([a-z-]*\) .*/\1 \2/p')
	[ "$got" = "$1" ] || fail "installed is '$got', expected '$1'"
}

# ---- the official agent, as the hub's install.sh installs it ----
sh "$W/install.sh" --server https://hub.invalid --token "$(printf 'a%.0s' $(seq 64))" --binary "$W/official"
running || fail "official agent not running"
UNIT_BEFORE=$(sha256sum "$SVC" | cut -d' ' -f1)
pass "official agent installed ($INIT)"

bundle good1 v1
bundle good2 v2
bundle wrongkey v1 "$EDITION" other
bundle prodedition v1 custom-linux
other_arch=x86_64
[ "$ARCH" = x86_64 ] && other_arch=aarch64
bundle wrongarch v1 "$EDITION" key "$other_arch"
# Claims the trusted key's id, but is signed by the other key.
bundle forged v1 "$EDITION" other "" pub
# Named for this machine, but the manifest inside says the other architecture.
bundle otherarch v1 "$EDITION" key "$other_arch"
for f in "$NAME-$other_arch.manifest" "$NAME-$other_arch.manifest.sig" "$NAME-$other_arch-unknown-linux-musl"; do
	mv "$W/otherarch/$f" "$W/otherarch/$(echo "$f" | sed "s/$other_arch/$ARCH/")"
done
bundle tampered v1
printf 'x' >>"$W/tampered/$NAME-$ARCH-unknown-linux-musl"
bundle badinstaller v1
echo 'echo pwned' >>"$W/badinstaller/install-custom.sh"

# ---- first switch: verified with a key obtained independently ----
refused "first switch without --first-install" sh "$W/good1/install-custom.sh"
refused "first switch without a key or hash" sh "$W/good1/install-custom.sh" --first-install
FP=$("$HERE/release.sh" fingerprint "$W/pub.pem")
OFP=$("$HERE/release.sh" fingerprint "$W/otherpub.pem")
refused "first switch with a key but no independently recorded fingerprint" sh "$W/good1/install-custom.sh" --first-install --trust-key "$W/pub.pem"
# The attack a downloaded key allows: a release signed by another key, shipped
# with that key's file. Only the recorded fingerprint stops it.
refused "first switch, release and key file both substituted (recorded fingerprint differs)" sh "$W/wrongkey/install-custom.sh" --first-install --trust-key "$W/otherpub.pem" --fingerprint "$FP"
refused "first switch, signed by an untrusted key" sh "$W/wrongkey/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, the untrusted key offered with its own fingerprint (manifest names another key)" sh "$W/good1/install-custom.sh" --first-install --trust-key "$W/otherpub.pem" --fingerprint "$OFP"
refused "first switch, binary altered after signing" sh "$W/tampered/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, installer altered after signing" sh "$W/badinstaller/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, manifest for another architecture" sh "$W/wrongarch/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, manifest naming the trusted key but signed by another" sh "$W/forged/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, this machine's file names around another architecture's manifest" sh "$W/otherarch/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, production edition named by a test release" sh "$W/prodedition/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
refused "first switch, wrong manifest hash" sh "$W/good1/install-custom.sh" --first-install --manifest-sha256 "$(printf '0%.0s' $(seq 64))"

sh "$W/good1/install-custom.sh" --first-install --trust-key "$W/pub.pem" --fingerprint "$FP"
version_is "1.3.0.1 $EDITION"
[ "$(sha256sum "$SVC" | cut -d' ' -f1)" = "$UNIT_BEFORE" ] || fail "the service definition changed"
running || fail "custom agent not running"
uid=$(awk '/^Uid:/ { print $2 }' "/proc/$(pidof monitor-agent | cut -d' ' -f1)/status")
[ "$uid" = "$(id -u monitor-agent)" ] || fail "the agent runs as uid $uid"
pass "first switch to 1.3.0.1 verified with the independent key; service unchanged; runs as monitor-agent (uid $uid)"

# ---- upgrades: the installed agent verifies its successor ----
refused "upgrade signed by an untrusted key" sh -c "$BIN verify-release '$W/wrongkey/$NAME-$ARCH.manifest' && sh '$W/wrongkey/install-custom.sh'"
refused "upgrade with an altered binary" sh "$W/tampered/install-custom.sh"
refused "upgrade with another architecture's manifest" sh "$W/wrongarch/install-custom.sh"
refused "upgrade naming the trusted key but signed by another" sh "$W/forged/install-custom.sh"
refused "upgrade with another architecture's manifest under this machine's names" sh "$W/otherarch/install-custom.sh"
refused "upgrade to a production-edition manifest" sh "$W/prodedition/install-custom.sh"
"$BIN" verify-release "$W/good2/$NAME-$ARCH.manifest"
sh "$W/good2/install-custom.sh"
version_is "1.3.0.2 $EDITION"
pass "upgrade 1.3.0.1 -> 1.3.0.2 verified by the installed agent"
refused "downgrade without --allow-downgrade" sh "$W/good1/install-custom.sh"
sh /opt/monitor/custom/current/install-custom.sh --rollback
version_is "1.3.0.1 $EDITION"
pass "rollback to the kept 1.3.0.1, signature verified again"
sh /opt/monitor/custom/current/install-custom.sh --rollback
version_is "1.3.0.2 $EDITION"
pass "second rollback returns to 1.3.0.2"
sh "$W/good1/install-custom.sh" --allow-downgrade
version_is "1.3.0.1 $EDITION"
sh "$W/good2/install-custom.sh"
pass "an explicitly authorised downgrade and back"

# ---- the production build accepts nothing signed by a test key ----
if "$W/prod" verify-release "$W/good2/$NAME-$ARCH.manifest" >"$W/out" 2>&1; then fail "production build accepted a test release"; fi
pass "production build refuses a test-key release -- $(tail -n 1 "$W/out")"

# ---- exposure collection, switched locally ----
grep -q '^MONITOR_EXPOSURE=' "$ENVF" && fail "exposure on before it was enabled"
sh /opt/monitor/custom/current/install-custom.sh --exposure on
grep -qx 'MONITOR_EXPOSURE=1' "$ENVF" || fail "exposure not recorded"
[ "$(stat -c %a "$ENVF")" = 600 ] || fail "env file mode changed"
running || fail "agent not running with exposure on"
pass "exposure on (env file 0600, agent running)"
sh /opt/monitor/custom/current/install-custom.sh --exposure off
grep -q '^MONITOR_EXPOSURE=' "$ENVF" && fail "exposure still on"
pass "exposure off"

# ---- collection under the service's own restrictions ----
python3 -c '
import socket, time
s = []
def tcp(fam, addr, v6only=False):
    x = socket.socket(fam, socket.SOCK_STREAM); x.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    if v6only: x.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
    x.bind(addr); x.listen(); s.append(x)
def udp(fam, addr):
    x = socket.socket(fam, socket.SOCK_DGRAM); x.bind(addr); s.append(x)
tcp(socket.AF_INET, ("0.0.0.0", 7001)); tcp(socket.AF_INET6, ("::", 7002), True)
tcp(socket.AF_INET, ("127.0.0.1", 7003)); udp(socket.AF_INET, ("0.0.0.0", 7004)); udp(socket.AF_INET6, ("::1", 7005))
time.sleep(90)
' &
LISTENERS=$!
sleep 1
if [ "$INIT" = systemd ]; then
	# Every directive of the unit the official installer writes.
	sandbox() {
		systemd-run --quiet --wait --pipe --collect -p User=monitor-agent -p NoNewPrivileges=yes -p RestrictSUIDSGID=yes \
			-p ProtectSystem=strict -p ProtectHome=yes -p PrivateTmp=yes -p PrivateDevices=yes \
			-p "RestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX" -p MemoryMax=64M "$@" "$BIN" exposure-check
	}
	sandbox >"$W/exposure.json" 2>"$W/exposure.err"
	sandbox -p ProcSubset=pid >"$W/hidden.json" 2>/dev/null
	grep -q '"status":"unsupported"' "$W/hidden.json" || fail "ProcSubset=pid did not read as unsupported: $(cat "$W/hidden.json")"
	pass "a sandbox hiding /proc/net reads as unsupported, not as no ports"
else
	su -s /bin/sh monitor-agent -c "$BIN exposure-check" >"$W/exposure.json" 2>"$W/exposure.err"
fi
kill "$LISTENERS" 2>/dev/null || true
cat "$W/exposure.err"
grep -q '"status":"ok"' "$W/exposure.json" || fail "collection as monitor-agent: $(cat "$W/exposure.json")"
for want in '"t","0.0.0.0",7001' '"t","::",7002' '"t","127.0.0.1",7003' '"u","0.0.0.0",7004' '"u","::1",7005'; do
	grep -qF "[$want" "$W/exposure.json" || fail "collection as monitor-agent missed $want"
done
for absent in '"pid"' '"user"' '"uid"' '"comm"' '"cmdline"'; do
	grep -qF "$absent" "$W/exposure.json" && fail "collection names $absent"
done
pass "collection as monitor-agent under the service restrictions saw all five root-owned test endpoints, and no process or user"

# ---- back to the official agent, through the official installer ----
sh "$W/install.sh" --upgrade --binary "$W/official"
"$BIN" version >/dev/null 2>&1 && fail "the official binary is not back"
running || fail "official agent not running"
pass "switched back to the official agent with install.sh --upgrade"
