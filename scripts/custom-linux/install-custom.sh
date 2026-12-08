#!/bin/sh
# Enhanced fork: installs, upgrades or rolls back the custom Linux edition of
# monitor-agent, and switches its exposure collection. See custom/LINUX.md.
#
# Run as root, from a root-owned directory holding one release of the
# edition (from its GitHub release, or relayed by a hub -- the source does not
# matter, the signature does):
#
#   monitor-agent-custom-<arch>-unknown-linux-musl
#   monitor-agent-custom-<arch>.manifest
#   monitor-agent-custom-<arch>.manifest.sig
#   install-custom.sh   (this file, named in the manifest)
#
# Upgrade (the custom edition is installed; it verifies its successor, and
# should be asked to before this script runs, as the documented command does):
#   /opt/monitor/monitor-agent verify-release ./monitor-agent-custom-<arch>.manifest && sh ./install-custom.sh
# First switch from the official agent (nothing installed can verify yet),
# with the key's full fingerprint as you recorded it yourself at the key
# ceremony (custom/KEY-CEREMONY.md), never as a download shows it:
#   sh ./install-custom.sh --first-install --trust-key release.pem --fingerprint <64 hex>
#   sh ./install-custom.sh --first-install --manifest-sha256 <hex>   # verified on another machine
# Rollback to the previous custom release kept on this machine:
#   sh /opt/monitor/custom/current/install-custom.sh --rollback
# Exposure collection on this node (no binary change):
#   sh /opt/monitor/custom/current/install-custom.sh --exposure on|off
#   sh /opt/monitor/custom/current/install-custom.sh --status
#
# Nothing here downloads anything, and nothing gives the agent more than the
# official installer did: same user, same unit, same sandbox. The unit and
# the env file are left as they are, apart from MONITOR_EXPOSURE.
set -eu
PATH="$PATH:/usr/sbin:/sbin"
umask 077

ROOT="/opt/monitor"
BIN="$ROOT/monitor-agent"
ENV_FILE="$ROOT/agent.env"
KEEP="$ROOT/custom"
UNIT_FILE="/etc/systemd/system/monitor-agent.service"
RC_FILE="/etc/init.d/monitor-agent"
NAME="monitor-agent-custom"
# Fixed per release; a test release (custom-linux-test) is built with its own.
EDITION_EXPECTED="custom-linux"

FIRST=""
TRUST_KEY=""
FINGERPRINT=""
MANIFEST_SHA=""
DOWNGRADE=""
EXPOSURE=""
ROLLBACK=""
STATUS=""
BUNDLE=$(dirname "$0")

die() {
	echo "install-custom: $*" >&2
	exit 1
}

while [ $# -gt 0 ]; do
	case "$1" in
	--first-install) FIRST=1; shift ;;
	--trust-key) TRUST_KEY="${2:-}"; shift 2 ;;
	--fingerprint) FINGERPRINT=$(printf '%s' "${2:-}" | tr 'A-F' 'a-f' | tr -d ' :'); shift 2 ;;
	--manifest-sha256) MANIFEST_SHA="${2:-}"; shift 2 ;;
	--allow-downgrade) DOWNGRADE=1; shift ;;
	--exposure) EXPOSURE="${2:-}"; shift 2 ;;
	--rollback) ROLLBACK=1; shift ;;
	--status) STATUS=1; shift ;;
	--bundle) BUNDLE="${2:-}"; shift 2 ;;
	*) die "unknown option $1 (see the comment at the top of this file)" ;;
	esac
done

[ "$(id -u)" = 0 ] || die "run as root"
case "$EXPOSURE" in "" | on | off) ;; *) die "--exposure takes on or off" ;; esac

case "$(uname -m)" in
x86_64 | amd64) ARCH=x86_64 ;;
aarch64 | arm64) ARCH=aarch64 ;;
*) die "unsupported architecture $(uname -m)" ;;
esac
MANIFEST="$NAME-$ARCH.manifest"
BINARY="$NAME-$ARCH-unknown-linux-musl"

if [ -d /run/systemd/system ] && [ -f "$UNIT_FILE" ]; then
	INIT=systemd
elif [ -f "$RC_FILE" ]; then
	INIT=openrc
else
	die "no monitor-agent service here; install the official agent first with the hub's install.sh, then switch"
fi

# The edition and version of the binary in place: empty for the official
# agent, which has no `version` command.
installed_info() {
	"$BIN" version 2>/dev/null | sed -n 's/^monitor-agent \([0-9.]*\) (\([a-z-]*\) .*/\1 \2/p' | head -n 1
}

status() {
	echo "binary:   $BIN ($(installed_info || true))"
	if grep -q '^MONITOR_EXPOSURE=1' "$ENV_FILE" 2>/dev/null; then echo "exposure: on"; else echo "exposure: off"; fi
	for slot in current previous; do
		if [ -f "$KEEP/$slot/$MANIFEST" ]; then
			echo "$slot:  $(sed -n 's/^version //p' "$KEEP/$slot/$MANIFEST")"
		fi
	done
}

restart() {
	if [ "$INIT" = openrc ]; then
		rc-service monitor-agent restart >/dev/null
		sleep 3
		pidof monitor-agent >/dev/null
	else
		systemctl restart monitor-agent
		sleep 3
		systemctl is-active --quiet monitor-agent
	fi
}

# MONITOR_EXPOSURE in the root-only env file, rewritten whole and renamed into
# place so the token is never in a file another user could read.
set_exposure() {
	[ -f "$ENV_FILE" ] || die "$ENV_FILE is missing"
	NEW=$(mktemp "$ENV_FILE.XXXXXX")
	grep -v '^MONITOR_EXPOSURE=' "$ENV_FILE" >"$NEW" || true
	[ "$1" = on ] && echo "MONITOR_EXPOSURE=1" >>"$NEW"
	chmod 0600 "$NEW"
	mv -f "$NEW" "$ENV_FILE"
}

if [ -n "$STATUS" ]; then
	status
	exit 0
fi

# The sandbox the official installer wrote must still be there: this edition
# is never run as root or with fewer restrictions.
if [ "$INIT" = systemd ]; then
	for line in User=monitor-agent NoNewPrivileges=yes ProtectSystem=strict ProtectHome=yes PrivateDevices=yes; do
		grep -qx "$line" "$UNIT_FILE" || die "$UNIT_FILE lacks $line; reinstall the official agent to restore its unit first"
	done
else
	grep -qx 'command_user="monitor-agent"' "$RC_FILE" || die "$RC_FILE does not run the agent as monitor-agent"
fi

# --exposure alone changes the setting and nothing else; with --first-install
# it is applied with the switch.
if [ -n "$EXPOSURE" ] && [ -z "$FIRST$ROLLBACK" ]; then
	set_exposure "$EXPOSURE"
	restart || die "monitor-agent did not come back after the change; see the service log"
	echo "exposure collection $EXPOSURE"
	exit 0
fi

INFO=$(installed_info || true)
INSTALLED_VERSION=${INFO% *}
INSTALLED_EDITION=${INFO#* }
[ -n "$INFO" ] || { INSTALLED_VERSION=""; INSTALLED_EDITION=""; }

if [ -n "$ROLLBACK" ]; then
	[ "$INSTALLED_EDITION" = "$EDITION_EXPECTED" ] || die "rollback needs the custom edition installed"
	[ -f "$KEEP/previous/$MANIFEST" ] || die "no previous custom release is kept on this machine"
	BUNDLE="$KEEP/previous"
	DOWNGRADE=1
fi

# Everything is verified and installed from a private copy, so nothing can
# change the files between the check and their use.
STAGE=$(mktemp -d "$ROOT/.custom-stage-XXXXXX")
trap 'rm -rf "$STAGE"' EXIT
for f in "$MANIFEST" "$MANIFEST.sig" "$BINARY" install-custom.sh; do
	[ -f "$BUNDLE/$f" ] || die "$BUNDLE/$f is missing"
	cp "$BUNDLE/$f" "$STAGE/$f"
done

field() { sed -n "s/^$1 //p" "$STAGE/$MANIFEST"; }

if [ "$INSTALLED_EDITION" = "$EDITION_EXPECTED" ] && [ -z "$FIRST" ]; then
	# The installed, already trusted binary verifies its successor with the
	# keys compiled into it.
	"$BIN" verify-release "$STAGE/$MANIFEST" ${DOWNGRADE:+--allow-downgrade} >/dev/null ||
		die "the installed agent refused this release (above); nothing was changed"
	echo "verified by the installed agent ($INSTALLED_VERSION)"
else
	# First switch: nothing on this machine can verify yet, so the signature
	# is checked with a key obtained independently of any hub.
	[ -n "$FIRST" ] || die "no custom edition is installed; a first switch needs --first-install (see custom/LINUX.md)"
	if [ -n "$TRUST_KEY" ]; then
		command -v openssl >/dev/null || die "openssl is not installed; verify on another machine and pass --manifest-sha256"
		# The key file may have come from anywhere; only the fingerprint
		# recorded independently by the owner makes it trusted.
		echo "$FINGERPRINT" | grep -Eqx '[0-9a-f]{64}' ||
			die "--trust-key needs --fingerprint: the key's full SHA-256 as you recorded it at the key ceremony"
		FP=$(openssl pkey -pubin -in "$TRUST_KEY" -outform DER 2>/dev/null | tail -c 32 | sha256sum | cut -d' ' -f1)
		[ "$FP" = "$FINGERPRINT" ] || die "$TRUST_KEY is not the key you recorded (its fingerprint is $FP)"
		ID=$(echo "$FP" | cut -c1-16)
		{ [ -n "$ID" ] && [ "$ID" = "$(field key)" ]; } || die "the manifest names key $(field key), not $TRUST_KEY ($ID)"
		openssl pkeyutl -verify -pubin -inkey "$TRUST_KEY" -rawin -in "$STAGE/$MANIFEST" \
			-sigfile "$STAGE/$MANIFEST.sig" >/dev/null 2>&1 || die "the manifest's signature does not verify with $TRUST_KEY"
		echo "signature verified with key $ID"
	elif [ -n "$MANIFEST_SHA" ]; then
		[ "$(sha256sum "$STAGE/$MANIFEST" | cut -d' ' -f1)" = "$MANIFEST_SHA" ] ||
			die "the manifest is not the one verified elsewhere (SHA-256 differs)"
		echo "manifest matches the SHA-256 verified on another machine"
	else
		die "--first-install needs --trust-key FILE --fingerprint HEX, or --manifest-sha256 HEX"
	fi
	[ "$(field name)" = "$NAME" ] || die "the manifest is not for $NAME"
	[ "$(field edition)" = "$EDITION_EXPECTED" ] || die "the manifest is for edition $(field edition)"
	[ "$(field arch)" = "$ARCH" ] || die "the manifest is for $(field arch), this machine is $ARCH"
	# Each file the manifest names, by size and hash, in the manifest's order.
	sed -n 's/^file //p' "$STAGE/$MANIFEST" | {
		n=0
		while read -r fname size sha; do
			n=$((n + 1))
			[ -f "$STAGE/$fname" ] || die "$fname is not in the release"
			[ "$(wc -c <"$STAGE/$fname" | tr -d ' ')" = "$size" ] || die "$fname has the wrong size"
			[ "$(sha256sum "$STAGE/$fname" | cut -d' ' -f1)" = "$sha" ] || die "$fname does not match the manifest"
		done
		[ "$n" = 2 ] || die "the manifest names $n files, not 2"
	}
fi

# The new binary checks the same release with its own keys before it is
# installed: a release it could not verify would leave no way to upgrade it.
chmod 0755 "$STAGE/$BINARY"
"$STAGE/$BINARY" verify-release "$STAGE/$MANIFEST" --installed-version "${INSTALLED_VERSION:-0.0.0.0}" \
	${DOWNGRADE:+--allow-downgrade} >/dev/null || die "the new binary does not accept its own release; nothing was changed"
NEW_VERSION=$(field version)

if [ "$INIT" = openrc ]; then rc-service monitor-agent stop >/dev/null 2>&1 || true; else systemctl stop monitor-agent || true; fi
cp -p "$BIN" "$BIN.old"
cp "$STAGE/$BINARY" "$BIN.new"
chmod 0755 "$BIN.new"
mv -f "$BIN.new" "$BIN"
[ -z "$EXPOSURE" ] || set_exposure "$EXPOSURE"
if ! restart || [ "$(installed_info)" != "$NEW_VERSION $EDITION_EXPECTED" ]; then
	mv -f "$BIN.old" "$BIN"
	restart || true
	die "the new agent did not start; the previous binary is back in place and was restarted"
fi
rm -f "$BIN.old"

# Keep this release, and the one before it, for --rollback.
mkdir -p "$KEEP"
chmod 0700 "$KEEP"
if [ -n "$ROLLBACK" ]; then
	# The two kept releases trade places, so a second --rollback undoes the first.
	rm -rf "$KEEP/swap"
	mv "$KEEP/current" "$KEEP/swap"
	mv "$KEEP/previous" "$KEEP/current"
	mv "$KEEP/swap" "$KEEP/previous"
else
	rm -rf "$KEEP/previous"
	[ ! -d "$KEEP/current" ] || mv "$KEEP/current" "$KEEP/previous"
	mkdir "$KEEP/current"
	cp "$STAGE/$MANIFEST" "$STAGE/$MANIFEST.sig" "$STAGE/$BINARY" "$STAGE/install-custom.sh" "$KEEP/current/"
fi
echo "monitor-agent $NEW_VERSION ($EDITION_EXPECTED) installed"
status
