#!/bin/sh
# Enhanced fork: installs, upgrades, reinstalls or rolls back the custom Linux
# edition of monitor-agent ("Linux 增强版"), and switches its exposure
# collection. See custom/LINUX.md.
#
# Normally started by the owner's independently kept bootstrap (the
# 「Linux 增强版引导脚本」, scripts/custom-linux/bootstrap.sh), which downloads
# one release, verifies it with the owner's pinned keys, and only then runs
# this file from it. Run as root, from a root-owned directory holding the
# release (from its GitHub release, or relayed by a hub -- the source does not
# matter, the signature does):
#
#   monitor-agent-custom-<arch>-unknown-linux-musl
#   monitor-agent-custom-<arch>.manifest
#   monitor-agent-custom-<arch>.manifest.sig
#   install-custom.sh   (this file, named in the manifest)
#
# What it does depends on what this machine has, never on a remote request:
#   nothing installed   a fresh install, through the official installer embedded
#                       below (its exact bytes are part of this signed file), with
#                       the verified custom binary; needs --server and --token-file
#   the official agent  replaced by the custom edition; node, token, interval,
#                       interface rules, service user and sandbox are kept
#   the custom edition  upgraded, reinstalled, or left alone when nothing differs
# A first install or a switch needs an anchor obtained independently of any
# hub: --trust-key PEM --fingerprint HEX (the key's full SHA-256 from the
# owner's own record) or --manifest-sha256 HEX (verified on another machine).
# Once the custom edition is installed, the installed agent verifies every
# later release with the keys compiled into it, and refuses a downgrade.
#
#   sh ./install-custom.sh --first-install --trust-key K --fingerprint FP \
#        [--server URL --token-file F] [--interval N] [--iface LIST] [--replace-token] [--dry-run]
#   sh /opt/monitor/custom/current/install-custom.sh --upgrade --from hub|github|URL --version V [--dry-run]
#   sh /opt/monitor/custom/current/install-custom.sh --rollback
#   sh /opt/monitor/custom/current/install-custom.sh --exposure on|off
#   sh /opt/monitor/custom/current/install-custom.sh --status
#
# Exposure collection: on when this edition replaces the official agent or is
# installed fresh (choosing and running this installer locally is the opt-in);
# kept as it is on every upgrade and reinstall; --exposure on|off overrides.
#
# Exit status: 0 done or nothing to do; 1 failed, with the previous state
# restored; 3 installed and running, but its connection to the hub was not seen
# within MONITOR_CONNECT_WAIT seconds (60) -- not rolled back, the hub or the
# network may just be away; 4 refused before anything changed (edition,
# downgrade, identity conflict).
#
# Nothing here gives the agent more than the official installer does: same
# user, same unit, same sandbox. No daemon, no timer, no self-update.
set -eu
PATH="$PATH:/usr/sbin:/sbin"
umask 077

ROOT="/opt/monitor"
BIN="$ROOT/monitor-agent"
ENV_FILE="$ROOT/agent.env"
KEEP="$ROOT/custom"
TXN="$ROOT/.custom-txn"
UNIT_FILE="/etc/systemd/system/monitor-agent.service"
RC_FILE="/etc/init.d/monitor-agent"
LOG_FILE="/var/log/monitor-agent.log"
NAME="monitor-agent-custom"
# Fixed per release; a test release (custom-linux-test) is built with its own.
EDITION_EXPECTED="custom-linux"
GITHUB_RELEASES="https://github.com/AlanWalkBill123/agent/releases/download"
CONNECT_WAIT=${MONITOR_CONNECT_WAIT:-60}
if [ -d /run ]; then LOCK=/run/monitor-agent-custom.lock; else LOCK="$ROOT/.custom-lock"; fi

FIRST="" TRUST_KEY="" FINGERPRINT="" MANIFEST_SHA="" DOWNGRADE="" EXPOSURE="" ROLLBACK=""
STATUS="" UPGRADE="" FROM="" WANT_VERSION="" DRY="" SERVER="" TOKEN_FILE="" INTERVAL=""
IFACE="" IFACE_SET="" REPLACE_TOKEN=""
BUNDLE=$(dirname "$0")
STAGE=""

say() { echo "install-custom: $*"; }

# ---- BEGIN OFFICIAL INSTALLER (scripts/custom-linux/embed-official.sh; do not edit) ----
# The hub's install.sh, byte for byte. Run only for a fresh install, or where
# the node token, interval or interfaces change, always with --binary and the
# custom binary verified above it.
OFFICIAL_INSTALL_SHA256="ac895c9eaa4d4d93bda42b115fe47a3e1a8a4ab77a89d725074da9d7f5fc8d9d"
official_installer() {
	cat <<'MONITOR_OFFICIAL_INSTALL_SH'
#!/bin/sh
# Installs monitor-agent as a systemd or OpenRC service.
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --server URL --token TOKEN [options]
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --server URL --register KEY [options]
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --upgrade
#   curl -fsSL https://hub.example.com/install.sh | sh -s -- --uninstall
set -eu
# useradd and rc-update reside in sbin, which a root shell entered through `su`
# without `-` lacks on Debian: su keeps the caller's PATH unless ALWAYS_SET_PATH
# is set, and Debian does not set it.
PATH="$PATH:/usr/sbin:/sbin"

# Binary and token in one directory, the same one the hub uses, giving a node a
# single path to inspect and a single path to remove.
ROOT="/opt/monitor"
BIN="$ROOT/monitor-agent"
ENV_FILE="$ROOT/agent.env"
UNIT_FILE="/etc/systemd/system/monitor-agent.service"
RC_FILE="/etc/init.d/monitor-agent"
LOG_FILE="/var/log/monitor-agent.log"
SERVER=""
TOKEN=""
REGISTER=""
NAME=""
IFACE=""
IFACE_SET=""
INTERVAL=""
INSECURE=""
UNINSTALL=""
UPGRADE=""
BINARY=""

while [ $# -gt 0 ]; do
	# A flag with no argument: under set -u, `$2` aborts with the shell's own
	# message rather than the usage below, and `shift 2` cannot proceed.
	case "$1" in
	--server | --token | --register | --name | --iface | --interval | --binary)
		[ $# -ge 2 ] || { echo "$1 needs a value" >&2; exit 2; } ;;
	esac
	case "$1" in
	--server) SERVER="$2"; shift 2 ;;
	--token) TOKEN="$2"; shift 2 ;;
	--register) REGISTER="$2"; shift 2 ;;
	--name) NAME="$2"; shift 2 ;;
	--iface) IFACE="$2"; IFACE_SET=1; shift 2 ;;
	--interval) INTERVAL="$2"; shift 2 ;;
	--binary) BINARY="$2"; shift 2 ;;
	--insecure) INSECURE=1; shift ;;
	--uninstall) UNINSTALL=1; shift ;;
	--upgrade) UPGRADE=1; shift ;;
	*) echo "unknown option: $1" >&2; exit 2 ;;
	esac
done

[ "$(id -u)" = 0 ] || { echo "run as root" >&2; exit 1; }

# Removes exactly what an install writes and nothing else, for both init
# systems: the one present now need not be the one the install found, and
# systemctl fails outright where systemd is not PID 1 (WSL, containers) although
# the install left its files there. Each step therefore tolerates failure. The
# hub may be installed in $ROOT as well, so the directory is removed only once
# empty.
if [ -n "$UNINSTALL" ]; then
	rc-service monitor-agent stop 2>/dev/null || true
	rc-update del monitor-agent default >/dev/null 2>&1 || true
	systemctl disable --now monitor-agent 2>/dev/null || true
	rm -f "$UNIT_FILE" "$RC_FILE" "$LOG_FILE" "$BIN" "$BIN.old" "$ENV_FILE" \
		"$UNIT_FILE".install-* "$RC_FILE".install-*
	rm -rf "$ROOT"/.install-*
	systemctl daemon-reload 2>/dev/null || true
	userdel monitor-agent 2>/dev/null || deluser monitor-agent 2>/dev/null || true
	rmdir "$ROOT" 2>/dev/null || true
	echo "monitor-agent uninstalled"
	exit 0
fi

# Reinstalls the binary with what this machine already holds. It is the one
# command a whole fleet can be upgraded with, because it carries no credential
# and names no node: the token and the hub address come from the env file, which
# only an install writes. Registering is not reached, so it can neither add a
# node nor spend a key, and a machine with nothing installed is told to use the
# panel's command rather than quietly becoming a new node.
if [ -n "$UPGRADE" ]; then
	[ -z "$TOKEN$REGISTER" ] ||
		{ echo "--upgrade takes no --token or --register; it reuses what this machine holds" >&2; exit 2; }
	TOKEN=$(sed -n 's/^MONITOR_TOKEN=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	[ -n "$SERVER" ] || SERVER=$(sed -n 's/^MONITOR_SERVER=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	[ -n "$TOKEN" ] && [ -n "$SERVER" ] || {
		echo "no agent is installed here: $ENV_FILE holds no token and hub address." >&2
		echo "install it with the command from the panel instead" >&2
		exit 2
	}
fi

[ -n "$SERVER" ] && { [ -n "$TOKEN" ] || [ -n "$REGISTER" ]; } || {
	echo "usage: install.sh --server URL (--token TOKEN | --register KEY) [--interval SECONDS] [--iface LIST] [--binary FILE] [--insecure]" >&2
	echo "       install.sh --upgrade [--iface LIST] [--interval SECONDS] [--binary FILE]" >&2
	echo "       install.sh --uninstall" >&2
	echo "--name NAME names the node --register creates, which is otherwise named after its id. < > \" ' are dropped from it; the panel renames a node freely" >&2
	echo "--binary FILE installs an agent already placed on this machine instead of downloading it from the hub" >&2
	exit 2
}
[ -z "$BINARY" ] || [ -f "$BINARY" ] || { echo "--binary: no file at $BINARY" >&2; exit 2; }
# Names the node a registration creates. A token belongs to a node that already
# has a name, which the panel changes; silently dropping the flag there would
# read as a rename that never happened.
[ -z "$NAME" ] || [ -z "$TOKEN" ] ||
	{ echo "--name applies only with --register; rename an existing node in the panel" >&2; exit 2; }
# A setting of this machine, kept by a rerun without the flag for the reason
# given for --iface below: the batch command carries none at the default. It is
# read back from the service definition the last install wrote; a first install
# takes 1.
if [ -z "$INTERVAL" ]; then
	INTERVAL=$(cat "$UNIT_FILE" "$RC_FILE" 2>/dev/null | sed -n \
		-e 's/^ExecStart=.* --interval \([0-9][0-9]*\).*/\1/p' \
		-e 's/^command_args="--interval \([0-9][0-9]*\).*/\1/p' | tail -n 1)
	if [ -n "$INTERVAL" ]; then echo "keeping --interval $INTERVAL from the previous install"; else INTERVAL=1; fi
fi
case "$INTERVAL" in "" | *[!0-9]*) echo "interval must be an integer from 1 to 3600" >&2; exit 2 ;; esac
[ "$INTERVAL" -ge 1 ] && [ "$INTERVAL" -le 3600 ] || { echo "interval must be from 1 to 3600" >&2; exit 2; }
# Which interfaces carry this machine's traffic is known only on the machine,
# and the batch command a fleet shares cannot carry one value per machine. A
# rerun without --iface, the documented upgrade, therefore keeps the value in
# the env file; --iface '' clears it.
#
# A kept value is written back as found, the last assignment being the one
# systemd and OpenRC apply: root wrote it, both already read it, and a hand edit
# with quotes must not block every later upgrade. A value given here is held to
# what the agent accepts -- full names separated by commas, each optionally led
# by one `-` -- since the agent refuses anything else at startup and would
# restart forever while this script reported success. The character set also
# keeps it inert where OpenRC sources the file as shell.
if [ -z "$IFACE_SET" ]; then
	IFACE=$(sed -n 's/^MONITOR_IFACE=//p' "$ENV_FILE" 2>/dev/null | tail -n 1)
	[ -z "$IFACE" ] || echo "keeping --iface $IFACE from the previous install"
else
	case ",$IFACE," in
	*[!A-Za-z0-9._,-]* | *,-,* | *,--*)
		echo "--iface takes full interface names separated by commas, each optionally led by -, not: $IFACE" >&2
		exit 2
		;;
	esac
fi
# A bare host implies TLS, matching the upgrade the agent's ws_url() performs,
# and the same reversal under --insecure where the hub has no TLS to upgrade to.
# Without this the two diverge: the agent would dial wss:// while curl below
# defaults a scheme-less URL to http://, fetching over plaintext the binary about
# to run as root.
if [ -n "$INSECURE" ]; then SCHEME=http; else SCHEME=https; fi
# The scheme in lowercase, as every check below matches it: a hand-typed
# HTTP:// would otherwise pass the plaintext refusal.
lower_scheme() { printf '%s://%s' "$(printf '%s' "${1%%://*}" | tr 'A-Z' 'a-z')" "${1#*://}"; }
case "$SERVER" in
*://*) SERVER=$(lower_scheme "$SERVER") ;;
*) SERVER="$SCHEME://$SERVER" ;;
esac
# The agent already refuses plaintext ws:// to a remote hub, since the token
# would travel in the clear. The same address fetches the binary about to run as
# root here, so the same rule applies: over plain HTTP anyone on the path can
# substitute a binary of their own.
#
# --insecure overrides both halves for a hub reached at ip:port with no TLS in
# front, and says so explicitly: this is the one step of the install that cannot
# be corrected afterwards, because a substituted binary is already running as
# root by then.
#
# The test applies to the host alone, with scheme, port and path removed, and
# matches an address rather than a prefix: `127.evil.com` is a registered name
# resolving wherever its owner points it, and reading it as loopback would hand
# this plaintext channel to that owner.
HOST="${SERVER#*://}"
HOST="${HOST%%/*}"
# RFC 3986 places userinfo before the host, so `127.0.0.1:28080@evil.example.com`
# leaves a loopback address where the test below looks while curl, which parses
# the URL correctly, fetches from the owner of that name -- over plain HTTP, with
# the bytes installed 0755 and started as root a few lines below. A hub address
# never requires userinfo; the agent's own ws_url rejects it as well.
case "$HOST" in
*@*) echo "server URL must not contain '@': the host is whatever follows it" >&2; exit 2 ;;
esac
case "$HOST" in
"["*) HOST="${HOST#\[}"; HOST="${HOST%%]*}" ;;
*) HOST="${HOST%%:*}" ;;
esac
# A full dotted quad in 127/8 and nothing shorter, matching what the agent's
# is_loopback() accepts, since Rust's IpAddr parser accepts nothing shorter
# either -- `127.1` is a name to it, not an address. The two must agree, or this
# installs over plaintext against a hub the agent then refuses to dial: the unit
# is written, the service started, and it crash-loops on RestartSec while this
# script has reported success.
#
# The first arm excludes anything containing a letter, which is a registered name
# however it begins, and anything with more than four components, which is not an
# address.
case "$HOST" in
localhost | ::1) LOCAL=1 ;;
*[!0-9.]* | *.*.*.*.*) LOCAL="" ;;
127.[0-9]*.[0-9]*.[0-9]*) LOCAL=1 ;;
*) LOCAL="" ;;
esac
case "$SERVER" in
https://*) ;;
http://*)
	if [ -z "$LOCAL" ]; then
		[ -n "$INSECURE" ] || {
			echo "refusing plaintext http:// to a remote hub; use https://, or --insecure if it has no TLS" >&2
			exit 2
		}
		echo "warning: --insecure over plain HTTP to $SERVER" >&2
		echo "         the token and every report travel in the clear" >&2
		[ -n "$BINARY" ] || echo "         and the binary installed below is fetched over the same unverified channel" >&2
	fi
	;;
# Anything else is refused rather than left to curl: ftp:// or the agent's own
# ws:// would fetch the binary in the clear while escaping the test above.
*)
	echo "server URL must start with https:// or http://, not: $SERVER" >&2
	exit 2
	;;
esac
# systemd by the test sd_booted(3) performs, OpenRC by the runlevel it records
# once booted: either may be installed where it is not the running init (WSL, a
# container), and every service call below would fail there after the key is
# spent. Decided before
# the download and the registration for the same reason.
if [ -d /run/systemd/system ]; then
	INIT=systemd
elif [ -e /run/openrc/softlevel ] && command -v rc-update >/dev/null; then
	INIT=openrc
else
	echo "this installer needs systemd or OpenRC running as the init system" >&2
	if command -v systemctl >/dev/null || command -v rc-update >/dev/null; then
		echo "one is installed but did not boot this machine, as in WSL or a container" >&2
	fi
	exit 1
fi

# Alpine ships BusyBox adduser rather than useradd: -S system, -D no password,
# -H no home.
add_user() {
	if command -v useradd >/dev/null; then
		useradd --system --no-create-home --shell /usr/sbin/nologin monitor-agent
	else
		adduser -S -D -H -s /sbin/nologin monitor-agent
	fi
}

# The service user the agent runs as under either init system, created before
# the download and the registration, so a host where this fails keeps the agent
# it already runs and spends no registration key. One case passes this check
# without a user and is settled after the old agent stops; see there.
id -u monitor-agent >/dev/null 2>&1 || add_user ||
	{ echo "cannot create the system user monitor-agent" >&2; exit 1; }

case "$(uname -m)" in
x86_64 | amd64) ARCH=x86_64 ;;
aarch64 | arm64) ARCH=aarch64 ;;
*) echo "unsupported architecture: $(uname -m)" >&2; exit 1 ;;
esac

# The hub relays the binary, so a node need only reach the hub it already talks
# to: an IPv6-only or blocked machine cannot resolve github.com. A hub unable to
# fetch releases itself is configured with a GitHub proxy in its own settings,
# which is why none is requested here.
URL="${SERVER%/}/agent/$ARCH"

# Everything this install writes is written while the running agent still
# serves, into a directory of this run's own beside the final names, the
# download included and the binary before the registration: a full disk then
# ends the script before a key is spent or the agent is stopped, and what
# follows the stop is renames, which need no space. A run that stops early
# leaves nothing behind, and a concurrent one cannot remove what this one
# staged.
install -d -m 0755 "$ROOT"
# A run killed outright leaves its staging behind: a directory holding a whole
# binary, and a service definition beside the final one. Those untouched for a
# day belong to no live run.
find "$ROOT" -maxdepth 1 -name '.install-*' -mmin +1440 -exec rm -rf {} \; 2>/dev/null || true
find /etc/systemd/system /etc/init.d -maxdepth 1 -name 'monitor-agent*.install-*' -mmin +1440 \
	-exec rm -f {} \; 2>/dev/null || true
STAGE="" SERVICE_NEW=""
# Staged files are removed on any exit before they take their final names, and
# $ROOT once nothing is left in it. Until the stop below a signal is turned into
# an exit, since dash runs no EXIT trap for a signal that kills it; from the
# stop on, signals are ignored (see there).
trap 'rm -f ${SERVICE_NEW:+"$SERVICE_NEW"}; [ -z "$STAGE" ] || rm -rf "$STAGE"; rmdir "$ROOT" 2>/dev/null || true' EXIT
trap 'exit 1' HUP INT TERM
STAGE=$(mktemp -d "$ROOT/.install-XXXXXX")
TMP="$STAGE/monitor-agent"

# A machine whose link to the hub cannot carry the binary in time installs one
# uploaded beforehand: registration and the service then need only a few small
# requests. It is copied, so the file given is left as it was and may be $BIN
# itself.
if [ -n "$BINARY" ]; then
	echo "installing $BINARY instead of downloading"
	cp "$BINARY" "$TMP"
else
	echo "downloading monitor-agent ($ARCH)"
	# The hub relays four downloads at once and queues the rest for 30 seconds. A
	# batch run on more machines than drain in that time is turned away with 503,
	# which is retried here rather than failing the machine. Any other refusal is
	# final and shown with the hub's own reason, which --fail would discard.
	#
	# A connection cut before any byte arrived is retried too: some networks
	# reset a share of TLS handshakes to a CDN, which a second attempt usually
	# gets through, and such a cut costs about a second. Exit codes 16, 18, 35,
	# 52, 55, 56 and 92 are those cuts, 16 and 92 being their HTTP/2 form. One
	# that breaks off mid-transfer means a link too slow for the binary, where
	# each retry would wait minutes for the same end, so it stops at once; it and
	# cuts that outlast the retries both end with a pointer to --binary. A
	# refused connection, an unresolved name, a bad certificate or the 300 s
	# limit before any reply stop at once as well. The download precedes the
	# registration, so a retry spends nothing.
	TRIES=0
	while :; do
		RC=0 WHY=""
		OUT=$(curl -sSL --max-time 300 -w '%{http_code} %{size_download}' "$URL" -o "$TMP") || RC=$?
		CODE=${OUT% *} GOT=${OUT#* }
		case "$RC:$CODE:$GOT" in
		0:503:*) WHY="the hub is busy relaying to other machines" ;;
		16:*:0 | 18:*:0 | 35:*:0 | 52:*:0 | 55:*:0 | 56:*:0 | 92:*:0) WHY="the connection to the hub was cut" ;;
		*) break ;;
		esac
		[ "$TRIES" -lt 5 ] || break
		TRIES=$((TRIES + 1))
		echo "$WHY; retrying in 5 seconds"
		sleep 5
	done
	if [ "$RC" != 0 ]; then
		# Cut on every try, or broken off after the body began.
		case "$RC:$CODE:${WHY:+cut}" in
		*:cut | 16:200: | 18:200: | 28:200: | 56:200: | 92:200:)
			echo "the link to the hub did not carry the download; upload monitor-agent-$ARCH-unknown-linux-musl from the agent's latest release to this machine and rerun with --binary FILE" >&2 ;;
		esac
		exit 1
	fi
	[ "$CODE" = 200 ] ||
		{ printf 'download failed (HTTP %s): %s\n' "$CODE" "$(head -n 1 "$TMP" | cut -c1-500)" >&2; exit 1; }
fi
# A relay can answer 200 with something other than the program, such as a
# mirror's error page. Checked before the running agent is stopped, so a batch
# run through such a relay leaves each machine on the agent it had, rather than
# on bytes that cannot start while this script reports success.
[ "$(head -c 4 "$TMP")" = "$(printf '\177ELF')" ] ||
	{ echo "${BINARY:-the download} is not a Linux executable: $(head -n 1 "$TMP" | tr -cd '[:print:]' | cut -c1-200)" >&2; exit 1; }
# e_machine, as the hub checks what it relays: a file uploaded for the other
# architecture is refused here, before a key is spent or the old agent stops.
case "$ARCH:$(od -An -tu2 -j18 -N2 "$TMP" | tr -d ' ')" in
x86_64:62 | aarch64:183) ;;
*) echo "${BINARY:-the download} is not built for $ARCH; use monitor-agent-$ARCH-unknown-linux-musl" >&2; exit 1 ;;
esac

# Kept until the new binary has proved it starts; see not_started. Never over
# an existing copy: a run that died before that check left an unproven binary
# in $BIN, and the copy is the one that ran before it. A hard link: $BIN is
# replaced by a rename, which leaves this inode as it was, and a link takes no
# space.
if [ -f "$BIN" ] && [ ! -f "$BIN.old" ]; then
	ln "$BIN" "$STAGE/old" 2>/dev/null || cp "$BIN" "$STAGE/old"
fi
chmod 0755 "$TMP"

# Downloaded before the registration below, because that step spends a node: the
# key returns a token and the panel gains a row, while the env file recording it
# is only written once the binary is in place. A download that fails after
# registering therefore leaves an unusable node behind, and the rerun -- the
# documented way to recover -- registers a second one.
#
# --register exchanges a key for this node's own token, which is what allows one
# command to provision a batch of machines. The key is valid only within the
# window the panel opened and never becomes the credential the agent runs with.
if [ -z "$TOKEN" ]; then
	# Re-running the same command must not add a second node, so the token this
	# machine already holds travels with the key. The hub returns it unchanged
	# while it still opens a node, also after the window has closed; otherwise
	# the request is a new registration, which needs an open window. The env file
	# alone cannot tell a node deleted from the panel, and trusting it would keep
	# a revoked token while this installer reported success.
	#
	# Only for the same hub: a token issued by hub A means nothing to hub B.
	HELD=""
	# An env file written before the scheme was lowercased may hold HTTP://.
	CACHED=$(sed -n 's/^MONITOR_SERVER=//p' "$ENV_FILE" 2>/dev/null || true)
	if [ "$(lower_scheme "${CACHED%/}")" = "${SERVER%/}" ]; then
		HELD=$(sed -n 's/^MONITOR_TOKEN=//p' "$ENV_FILE" 2>/dev/null || true)
	fi
	# --name as given, which the hub trims and bounds. The hostname is not sent
	# in its place: it often carries the machine's address or the provider's
	# label, and the name reaches the public page. Without one the hub names
	# the node after its id.
	echo "registering ${NAME:-this machine} with the hub"
	# curl sends no header at all for an empty $HELD. The status follows the body
	# on a line of its own, so a refusal shows the hub's own reason: a closed
	# window, a lockout and a database error share one exit status under --fail.
	# A request that got no response stops here, with curl's own message. The
	# name travels on stdin: as an
	# argument, one beginning with @ would be read as a file to send.
	REPLY=$(printf '%s' "$NAME" | curl -sS --max-time 30 -w '\n%{http_code}' -H "Authorization: Bearer $REGISTER" \
		-H "X-Node-Token: $HELD" --data-binary @- "${SERVER%/}/api/agent/register") || exit 1
	CODE=$(printf '%s\n' "$REPLY" | tail -n 1)
	TOKEN=$(printf '%s\n' "$REPLY" | sed '$d')
	if [ "$CODE" != 200 ]; then
		# The hub answers in one line of text. A proxy or CDN in front may answer
		# with a page of HTML instead, of which the first line is enough.
		printf 'registration failed (HTTP %s): %s\n' "$CODE" "$(printf '%s\n' "$TOKEN" | head -n 1 | cut -c1-500)" >&2
		[ -z "$HELD" ] || echo "if this machine's node was deleted or its token reissued, the token it holds no longer counts." >&2
		exit 1
	fi
	[ -n "$TOKEN" ] || { echo "the hub answered without a token" >&2; exit 1; }
	if [ "$TOKEN" = "$HELD" ]; then
		echo "this machine is already registered; keeping its token and the name the panel shows"
	elif [ -n "$HELD" ]; then
		echo "the token this machine held no longer opens a node; registered as a new node."
		echo "if that token was reissued rather than its node deleted, delete the old node in the panel."
	fi
fi

# The token lives in a root-only environment file rather than the unit, keeping
# it out of `systemctl cat` and the world-readable journal. 0600 root is what
# keeps it private, since $ROOT itself is readable and holds the binaries. Set in
# a subshell, because the unit file written below is read by anyone debugging
# with `systemctl cat` and need not be 0600.
(
	umask 077
	cat >"$STAGE/agent.env" <<ENV
MONITOR_SERVER=$SERVER
MONITOR_TOKEN=$TOKEN
ENV
	[ -z "$IFACE" ] || printf 'MONITOR_IFACE=%s\n' "$IFACE" >>"$STAGE/agent.env"
)

# Whether systemd holds CAP_SYS_ADMIN, which installing the unit's seccomp
# filters under User= requires: a container that left the capability out of
# its bounding set (rootless Podman, LXC without it) fails the unit at step USER
# with 217/USER and "Failed to keep CAP_SYS_ADMIN". PID 1 is read rather than
# this shell, whose sets may hold more (entered with nsenter) or less (run from
# a restricted service) than systemd's. Both CapBnd and CapEff must carry bit
# 21, 0x200000, which lies in the low 32 bits, so only their last eight hex
# digits are matched. An unreadable status counts as absent: the unit then
# starts with less sandboxing instead of not starting.
has_cap_sys_admin() {
	for cap_set in CapBnd CapEff; do
		cap_bits=$(sed -n "s/^$cap_set:[[:space:]]*//p" /proc/1/status 2>/dev/null | tr -d '[:space:]')
		[ -n "$cap_bits" ] || return 1
		# Anything but 1-16 hex digits is not a capability mask.
		case "$cap_bits" in
		*[!0-9a-fA-F]* | ?????????????????*) return 1 ;;
		esac
		while [ ${#cap_bits} -lt 8 ]; do cap_bits=0$cap_bits; done
		# Bit 21 is 0x2 of the third digit of the low eight; 2367abef carry it.
		case "${cap_bits#"${cap_bits%????????}"}" in
		??[2367abefABEF]?????) ;;
		*) return 1 ;;
		esac
	done
}

# The service definition is staged beside its final name for the reason the
# files above are: /etc commonly shares a disk with $ROOT.
if [ "$INIT" = openrc ]; then
	SERVICE_FILE="$RC_FILE"
	SERVICE_NEW=$(mktemp "$RC_FILE.install-XXXXXX")
	cat >"$SERVICE_NEW" <<RC
#!/sbin/openrc-run
description="monitor agent"
command="$BIN"
command_args="--interval $INTERVAL${INSECURE:+ --insecure}"
supervisor="supervise-daemon"
command_user="monitor-agent"
respawn_delay=5
output_log="$LOG_FILE"
error_log="$LOG_FILE"

depend() {
	need net
}

# The token stays in the root-only env file rather than the service script;
# this runs as root, and the agent inherits what it exports. supervise-daemon
# opens the log only after dropping to command_user, so the file must be the
# agent's, including one an earlier install left to root.
start_pre() {
	checkpath --file --owner monitor-agent --mode 0600 $LOG_FILE
	set -a
	. $ENV_FILE
	set +a
}
RC
else
	SERVICE_FILE="$UNIT_FILE"
	SECCOMP=""
	if has_cap_sys_admin; then
		SECCOMP=1
	else
		echo "warning: /proc/1/status shows no CAP_SYS_ADMIN for systemd, or could not be read; the unit leaves out RestrictSUIDSGID=, PrivateDevices= and RestrictAddressFamilies=" >&2
	fi
	SERVICE_NEW=$(mktemp "$UNIT_FILE.install-XXXXXX")
	{
		cat <<UNIT
[Unit]
Description=monitor agent
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
EnvironmentFile=$ENV_FILE
ExecStart=$BIN --interval $INTERVAL${INSECURE:+ --insecure}
Restart=always
RestartSec=5
# A fixed user rather than DynamicUser=: when the mount namespace cannot be
# created, as in an LXC container without nesting, systemd skips ProtectSystem=
# and the other mount sandboxing for a unit with a static User=, but refuses to
# start one with DynamicUser= and exits 226/NAMESPACE. DynamicUser= also implied
# RestrictSUIDSGID=, which is therefore stated below where systemd can apply it.
#
# RestrictSUIDSGID=, PrivateDevices= and RestrictAddressFamilies= each install
# a seccomp filter (PrivateDevices= also mounts a private /dev), so they are
# written only where systemd holds CAP_SYS_ADMIN (has_cap_sys_admin). The mount
# sandboxing below needs no capability: where unshare() fails, systemd runs the
# unit without it.
User=monitor-agent
NoNewPrivileges=yes
UNIT
		if [ -n "$SECCOMP" ]; then
			cat <<'UNIT'
RestrictSUIDSGID=yes
PrivateDevices=yes
# AF_NETLINK is how getifaddrs(3) obtains this host's own addresses from the
# kernel; without it the agent reports none. AF_UNIX is what if_nametoindex(3)
# opens to read a nameserver such as fe80::1%wlan0 in resolv.conf; without it
# musl skips that nameserver, and when it is the only one every lookup fails
# with "Try again".
RestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX
UNIT
		fi
		cat <<'UNIT'
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
MemoryMax=64M

[Install]
WantedBy=multi-user.target
UNIT
	} >"$SERVICE_NEW"
	chmod 0644 "$SERVICE_NEW"
fi

# Stop an agent already running here before replacing its binary. The service
# name is fixed, so a reinstall could never start a second copy, but without this
# the new binary lands beneath a live process and only the restart at the end
# picks it up. Placed after every write above, so a node that cannot fetch or
# store the new files keeps running.
#
# From here to the health check the agent is down or unproven, and an
# interrupted run would leave it so. Signals that would end or pause the run are
# ignored until it ends, and a failed command no longer ends it: the health
# check settles every step, reporting a running agent or rolling back. Output
# can fail too, once the terminal has gone or a pipe reader has died.
trap '' HUP INT QUIT TERM TSTP PIPE
set +e
if [ "$INIT" = openrc ]; then
	rc-service monitor-agent stop 2>/dev/null || true
else
	systemctl stop monitor-agent 2>/dev/null || true
	# An agent installed before the fixed user ran under DynamicUser=, and while
	# it runs nss-systemd resolves its transient user of the same name: the check
	# above passes, and useradd refuses the name as taken. Stopping the unit
	# releases that user, so the fixed one is created here. Should that fail, the
	# old binary and unit are still in place and are started again.
	id -u monitor-agent >/dev/null 2>&1 || add_user || {
		systemctl start monitor-agent 2>/dev/null || true
		echo "cannot create the system user monitor-agent" >&2
		exit 1
	}
fi
# The new agent is not running. The binary it replaced is put back and started
# again before anything is reported, so a failed upgrade leaves the machine
# reporting as before; the unit and env file just written suit that binary as
# well, since an upgrade keeps the token and the settings. A first install has
# nothing to put back.
not_started() {
	if [ -f "$BIN.old" ]; then
		mv -f "$BIN.old" "$BIN"
		if [ "$INIT" = openrc ]; then
			rc-service monitor-agent restart >/dev/null 2>&1
		else
			systemctl restart monitor-agent
		fi
		echo "monitor-agent did not start; see: $1" >&2
		echo "the previous monitor-agent binary is back in place and was restarted" >&2
	else
		echo "monitor-agent did not start; see: $1" >&2
	fi
	exit 1
}

if ! { { [ ! -f "$STAGE/old" ] || mv -f "$STAGE/old" "$BIN.old"; } &&
	mv -f "$STAGE/monitor-agent" "$BIN" &&
	mv -f "$STAGE/agent.env" "$ENV_FILE" &&
	mv -f "$SERVICE_NEW" "$SERVICE_FILE"; }; then
	echo "the new files could not be renamed into place" >&2
	not_started "the message above"
fi

if [ "$INIT" = openrc ]; then
	# Executable only under its final name, so a staged copy left by a killed
	# run is never taken for a service.
	chmod 0755 "$RC_FILE"
	rc-update add monitor-agent default >/dev/null
	rc-service monitor-agent restart
	# supervise-daemon reports the service started while it respawns an agent
	# that exits at once, so the process itself is what is looked for, inside
	# the respawn delay. pidof rather than pgrep -x, which BusyBox matches
	# against the full path.
	sleep 3
	pidof monitor-agent >/dev/null || not_started "$LOG_FILE"
	rm -f "$BIN.old"
	echo "monitor-agent installed; follow it with: tail -f $LOG_FILE"
	exit 0
fi

systemctl daemon-reload
systemctl enable monitor-agent >/dev/null
# restart rather than `enable --now`: --now leaves an already-running service
# untouched, so reinstalling over a live agent would keep the old binary
# running.
systemctl restart monitor-agent
# Type=simple counts the service started once it is forked, so `restart` above
# succeeds also for one that fails at once -- a user it cannot resolve
# (217/USER), a binary that exits -- and is then restarted every RestartSec.
# Checked inside that window, so a batch run shows the failure on the machine
# where it happened rather than a line reading "installed".
sleep 3
systemctl is-active --quiet monitor-agent || not_started "journalctl -u monitor-agent -n 20"
rm -f "$BIN.old"
echo "monitor-agent installed; follow it with: journalctl -u monitor-agent -f"
MONITOR_OFFICIAL_INSTALL_SH
}
# ---- END OFFICIAL INSTALLER ----

die() {
	echo "install-custom: $*" >&2
	exit 1
}
refuse() {
	echo "install-custom: $*" >&2
	echo "install-custom: nothing was changed" >&2
	exit 4
}

while [ $# -gt 0 ]; do
	case "$1" in
	--trust-key | --fingerprint | --manifest-sha256 | --exposure | --bundle | --from | --version | --server | \
		--token-file | --interval | --iface)
		[ $# -ge 2 ] || die "$1 needs a value" ;;
	esac
	case "$1" in
	--first-install) FIRST=1; shift ;;
	--trust-key) TRUST_KEY="$2"; shift 2 ;;
	--fingerprint) FINGERPRINT=$(printf '%s' "$2" | tr 'A-F' 'a-f' | tr -d ' :'); shift 2 ;;
	--manifest-sha256) MANIFEST_SHA="$2"; shift 2 ;;
	--allow-downgrade) DOWNGRADE=1; shift ;;
	--exposure) EXPOSURE="$2"; shift 2 ;;
	--rollback) ROLLBACK=1; shift ;;
	--status) STATUS=1; shift ;;
	--bundle) BUNDLE="$2"; shift 2 ;;
	--upgrade) UPGRADE=1; shift ;;
	--from) FROM="$2"; shift 2 ;;
	--version) WANT_VERSION="$2"; shift 2 ;;
	--dry-run) DRY=1; shift ;;
	--server) SERVER="${2%/}"; shift 2 ;;
	--token-file) TOKEN_FILE="$2"; shift 2 ;;
	--interval) INTERVAL="$2"; shift 2 ;;
	--iface) IFACE="$2"; IFACE_SET=1; shift 2 ;;
	--replace-token) REPLACE_TOKEN=1; shift ;;
	*) die "unknown option $1 (see the comment at the top of this file)" ;;
	esac
done

[ "$(id -u)" = 0 ] || die "run as root"
case "$EXPOSURE" in "" | on | off) ;; *) die "--exposure takes on or off" ;; esac
[ -z "$WANT_VERSION" ] || echo "$WANT_VERSION" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+' ||
	die "--version takes four numbers, such as 1.3.0.2"
[ -z "$INTERVAL" ] || { echo "$INTERVAL" | grep -Eqx '[0-9]{1,4}' && [ "$INTERVAL" -ge 1 ] && [ "$INTERVAL" -le 3600 ]; } ||
	die "--interval takes 1 to 3600"
[ -z "$IFACE_SET" ] || case ",$IFACE," in *[!A-Za-z0-9._,-]* | *,-,* | *,--*) die "--iface: not a list of interface names: $IFACE" ;; esac
[ -z "$SERVER" ] || echo "$SERVER" | grep -Eqx 'https?://[^/[:space:]]+(/[A-Za-z0-9._~/-]*)?' ||
	die "--server is the hub's address, such as https://hub.example.com"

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
elif [ -d /run/systemd/system ]; then
	INIT=systemd-none
elif command -v rc-service >/dev/null 2>&1; then
	INIT=openrc-none
else
	INIT=none
fi

# ---- what this machine has ----

# The edition and version of the binary in place. The official agent has no
# `version` command: it refuses the argument at once and prints nothing here.
installed_info() {
	[ -x "$BIN" ] || return 0
	"$BIN" version 2>/dev/null | sed -n 's/^monitor-agent \([0-9.]*\) (\([a-z-]*\) .*/\1 \2/p' | head -n 1
}
env_value() { sed -n "s/^$1=//p" "$ENV_FILE" 2>/dev/null | tail -n 1; }
exposure_now() { if grep -q '^MONITOR_EXPOSURE=1' "$ENV_FILE" 2>/dev/null; then echo on; else echo off; fi; }
unit_interval() {
	cat "$UNIT_FILE" "$RC_FILE" 2>/dev/null | sed -n \
		-e 's/^ExecStart=.* --interval \([0-9][0-9]*\).*/\1/p' \
		-e 's/^command_args="--interval \([0-9][0-9]*\).*/\1/p' | tail -n 1
}
running() {
	case "$INIT" in
	openrc*) pidof monitor-agent >/dev/null 2>&1 ;;
	*) systemctl is-active --quiet monitor-agent 2>/dev/null ;;
	esac
}
sha() { sha256sum "$1" | cut -d' ' -f1; }

detect() {
	INFO=$(installed_info || true)
	if [ -n "$INFO" ]; then
		INSTALLED_VERSION=${INFO% *}
		INSTALLED_EDITION=${INFO#* }
	elif [ -f "$BIN" ] && [ -f "$ENV_FILE" ]; then
		INSTALLED_VERSION="" INSTALLED_EDITION=official
	else
		INSTALLED_VERSION="" INSTALLED_EDITION=""
	fi
	case "$INSTALLED_EDITION" in
	"") STATE=none ;;
	official) STATE=official ;;
	"$EDITION_EXPECTED") STATE=custom ;;
	*) STATE=other ;;
	esac
}
detect

status() {
	case "$STATE" in
	none) echo "agent:    not installed" ;;
	official) echo "agent:    official edition" ;;
	*) echo "agent:    $INSTALLED_VERSION ($INSTALLED_EDITION)" ;;
	esac
	if running; then echo "service:  running"; else echo "service:  not running"; fi
	if [ "$STATE" = custom ]; then echo "exposure: $(exposure_now)"; else echo "exposure: not collected by this edition"; fi
	for slot in current previous; do
		[ -f "$KEEP/$slot/$MANIFEST" ] && echo "$slot:  $(sed -n 's/^version //p' "$KEEP/$slot/$MANIFEST")"
	done
	return 0
}

if [ -n "$STATUS" ]; then
	status
	exit 0
fi

# ---- one run at a time ----

# A directory, which mkdir creates atomically on every system this runs on
# (BusyBox included). A lock left by a run that died is taken over. `exec`
# keeps the PID, so the release an --upgrade hands over to owns it already.
lock() {
	if mkdir "$LOCK" 2>/dev/null; then
		echo $$ >"$LOCK/pid"
		return 0
	fi
	holder=$(cat "$LOCK/pid" 2>/dev/null || true)
	[ "$holder" = "$$" ] && return 0
	if [ -n "$holder" ] && kill -0 "$holder" 2>/dev/null; then
		die "another install-custom.sh is running (pid $holder); wait for it to finish"
	fi
	rm -rf "$LOCK"
	mkdir "$LOCK" 2>/dev/null || die "could not take the lock $LOCK"
	echo $$ >"$LOCK/pid"
	say "took over the lock of a run that is gone (pid ${holder:-unknown})"
}
unlock() { [ "$(cat "$LOCK/pid" 2>/dev/null || true)" = "$$" ] && rm -rf "$LOCK"; return 0; }
cleanup() {
	[ -z "$STAGE" ] || rm -rf "$STAGE"
	unlock
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
lock

# ---- the service ----

service_stop() {
	case "$INIT" in
	openrc*) rc-service monitor-agent stop >/dev/null 2>&1 || true ;;
	*) systemctl stop monitor-agent 2>/dev/null || true ;;
	esac
}
service_restart() {
	case "$INIT" in
	openrc*) rc-service monitor-agent restart >/dev/null 2>&1 || return 1 ;;
	*) systemctl daemon-reload 2>/dev/null || true; systemctl restart monitor-agent || return 1 ;;
	esac
	sleep 3
	running
}

# The connection is confirmed by the agent's own "connected to" line, after
# the moment given. Not seeing it within the wait is reported, never rolled
# back: a hub being upgraded, or a network away, is not a broken install.
connected_since() {
	t0=$1
	n0=$2
	waited=0
	while [ "$waited" -lt "$CONNECT_WAIT" ]; do
		case "$INIT" in
		openrc*) tail -n "+$((n0 + 1))" "$LOG_FILE" 2>/dev/null | grep -q 'connected to ' && return 0 ;;
		*) journalctl -u monitor-agent --since "@$t0" -o cat 2>/dev/null | grep -q 'connected to ' && return 0 ;;
		esac
		sleep 2
		waited=$((waited + 2))
	done
	return 1
}
log_lines() { if [ -f "$LOG_FILE" ]; then wc -l <"$LOG_FILE" | tr -d ' '; else echo 0; fi; }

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

# Whether systemd (PID 1) holds CAP_SYS_ADMIN in both its bounding and
# effective sets: the official installer's own test (install.sh,
# has_cap_sys_admin, upstream v1.6.1), restated here because the embedded copy
# is data, not code this script calls. Without it, as in an unprivileged
# container, the official unit leaves out its seccomp directives
# (PrivateDevices= among them). An unreadable status counts as absent, as there.
systemd_has_cap_sys_admin() {
	for cap_set in CapBnd CapEff; do
		cap_bits=$(sed -n "s/^$cap_set:[[:space:]]*//p" /proc/1/status 2>/dev/null | tr -d '[:space:]')
		[ -n "$cap_bits" ] || return 1
		case "$cap_bits" in
		*[!0-9a-fA-F]* | ?????????????????*) return 1 ;;
		esac
		while [ ${#cap_bits} -lt 8 ]; do cap_bits=0$cap_bits; done
		case "${cap_bits#"${cap_bits%????????}"}" in
		??[2367abefABEF]?????) ;;
		*) return 1 ;;
		esac
	done
}

# The sandbox the official installer wrote must be there: this edition is never
# run as root or with fewer restrictions than the official agent on the same
# machine. PrivateDevices= is required wherever the official installer writes
# it, that is wherever systemd holds CAP_SYS_ADMIN.
check_hardening() {
	case "$INIT" in
	systemd)
		for line in User=monitor-agent NoNewPrivileges=yes ProtectSystem=strict ProtectHome=yes; do
			grep -qx "$line" "$UNIT_FILE" || return 1
		done
		if systemd_has_cap_sys_admin; then
			grep -qx PrivateDevices=yes "$UNIT_FILE" || return 1
		fi ;;
	openrc) grep -qx 'command_user="monitor-agent"' "$RC_FILE" || return 1 ;;
	esac
	return 0
}

# ---- interrupted runs ----

# A run that stops between stopping the agent and proving the new one leaves
# .custom-txn behind, holding what was there before (binary, env file, service
# definition). The next run puts it back before anything else; a fresh install
# that never completed is removed with the official installer it used. A run
# that stops while rotating the kept releases finishes the rotation.
restore_saved() {
	if [ -f "$TXN/bin" ]; then cp -p "$TXN/bin" "$BIN.restore" && mv -f "$BIN.restore" "$BIN"; fi
	[ ! -f "$TXN/env" ] || cp -p "$TXN/env" "$ENV_FILE"
	[ ! -f "$TXN/unit" ] || cp -p "$TXN/unit" "$UNIT_FILE"
	[ ! -f "$TXN/rc" ] || cp -p "$TXN/rc" "$RC_FILE"
	rm -f "$BIN.old"
}
# current -> .prev, .new -> current, .prev -> previous: each state between
# two renames is recognisable, so an interrupted rotation is completed.
finish_rotation() {
	if [ -d "$KEEP/.new" ]; then
		if [ -d "$KEEP/current" ] && [ ! -d "$KEEP/.prev" ]; then mv "$KEEP/current" "$KEEP/.prev"; fi
		rm -rf "$KEEP/current"
		mv "$KEEP/.new" "$KEEP/current"
	fi
	if [ -d "$KEEP/.prev" ]; then
		rm -rf "$KEEP/previous"
		mv "$KEEP/.prev" "$KEEP/previous"
	fi
	return 0
}
recover() {
	[ -d "$TXN" ] || { finish_rotation; return 0; }
	phase=$(cat "$TXN/phase" 2>/dev/null || echo unknown)
	case "$phase" in
	rotating)
		finish_rotation
		say "finished the release rotation of an interrupted run" ;;
	fresh)
		say "removing the fresh install an interrupted run left unfinished"
		[ ! -f "$TXN/official-install.sh" ] || sh "$TXN/official-install.sh" --uninstall >/dev/null 2>&1 || true
		rm -rf "$KEEP" ;;
	*)
		say "an interrupted run left this machine mid-change ($phase); restoring what was there before"
		restore_saved
		service_restart >/dev/null 2>&1 || true ;;
	esac
	rm -rf "$TXN"
}
if [ -z "$DRY" ]; then recover; fi
# Re-read: recovery may have put another binary back.
detect

begin() {
	rm -rf "$TXN"
	mkdir -m 0700 "$TXN"
	echo "$1" >"$TXN/phase"
	[ ! -f "$BIN" ] || cp -p "$BIN" "$TXN/bin"
	[ ! -f "$ENV_FILE" ] || cp -p "$ENV_FILE" "$TXN/env"
	[ ! -f "$UNIT_FILE" ] || cp -p "$UNIT_FILE" "$TXN/unit"
	[ ! -f "$RC_FILE" ] || cp -p "$RC_FILE" "$TXN/rc"
	return 0
}
phase() { echo "$1" >"$TXN/phase"; }

# ---- exposure alone ----

if [ -n "$EXPOSURE" ] && [ -z "$FIRST$ROLLBACK$UPGRADE$SERVER$TOKEN_FILE" ]; then
	[ "$STATE" = custom ] || refuse "this machine does not run the Linux 增强版 edition; exposure collection needs it"
	check_hardening || refuse "the service definition lacks its sandbox; reinstall the agent first"
	if [ "$(exposure_now)" = "$EXPOSURE" ]; then say "exposure collection is already $EXPOSURE"; exit 0; fi
	[ -z "$DRY" ] || { say "would switch exposure collection $EXPOSURE"; exit 0; }
	set_exposure "$EXPOSURE"
	service_restart || die "monitor-agent did not come back after the change; see the service log"
	say "exposure collection $EXPOSURE"
	exit 0
fi

# ---- --upgrade: fetch a release, have the installed agent verify it, run it ----

if [ -n "$UPGRADE" ]; then
	[ "$STATE" = custom ] ||
		refuse "this machine does not run the Linux 增强版 edition. The update command never switches editions: use the installation command of the node's 「Linux 增强版」 tab instead"
	[ -n "$FROM" ] || die "--upgrade needs --from hub, --from github or --from <address>"
	case "$FROM" in
	hub)
		server=$(env_value MONITOR_SERVER)
		[ -n "$server" ] || die "$ENV_FILE names no hub"
		base="${server%/}/agent/custom" ;;
	github)
		[ -n "$WANT_VERSION" ] || die "--from github needs --version"
		base="$GITHUB_RELEASES/custom-linux-v$WANT_VERSION" ;;
	# Plain http only on this machine's loopback (a local mirror, the tests);
	# the signature is checked either way.
	https://* | http://127.0.0.1[:/]* | http://localhost[:/]* | "http://[::1]"[:/]*) base="${FROM%/}" ;;
	*) die "--from takes hub, github or an https:// address" ;;
	esac
	command -v curl >/dev/null || die "curl is needed to download a release"
	install -d -m 0755 "$ROOT"
	STAGE=$(mktemp -d "$ROOT/.custom-dl-XXXXXX")
	say "downloading the release from $base"
	for f in "$MANIFEST" "$MANIFEST.sig" "$BINARY" install-custom.sh; do
		curl -fsSL --connect-timeout 20 --max-time 300 --retry 2 -o "$STAGE/$f" "$base/$f" ||
			die "could not download $f from $base; nothing was changed"
	done
	got=$(sed -n 's/^version //p' "$STAGE/$MANIFEST")
	[ -z "$WANT_VERSION" ] || [ "$got" = "$WANT_VERSION" ] ||
		die "$base offers $got, not the requested $WANT_VERSION; nothing was changed"
	# The installed agent, already trusted, checks everything with its own keys
	# -- signature, edition, architecture, both files, no downgrade -- before
	# anything downloaded runs.
	"$BIN" verify-release "$STAGE/$MANIFEST" >/dev/null ||
		refuse "the installed agent refused this release (above)"
	if [ "$got" = "$INSTALLED_VERSION" ]; then
		say "already $got, the version offered; nothing to do"
		exit 0
	fi
	say "verified $got with the installed agent's keys; installing it"
	set -- --bundle "$STAGE"
	[ -z "$DRY" ] || set -- "$@" --dry-run
	# The verified installer of the new release takes over (same PID, so it
	# owns the lock); its own copy of the files is re-verified there.
	exec sh "$STAGE/install-custom.sh" "$@"
fi

# ---- the release to install, verified ----

[ "$STATE" != other ] ||
	refuse "this machine runs edition $INSTALLED_EDITION, which this $EDITION_EXPECTED release does not replace"
if [ -n "$ROLLBACK" ]; then
	[ "$STATE" = custom ] || refuse "rollback needs the Linux 增强版 edition installed"
	[ -f "$KEEP/previous/$MANIFEST" ] || refuse "no previous custom release is kept on this machine"
	BUNDLE="$KEEP/previous"
	DOWNGRADE=1
fi

install -d -m 0755 "$ROOT"
find "$ROOT" -maxdepth 1 -name '.custom-stage-*' -mmin +1440 -exec rm -rf {} \; 2>/dev/null || true
STAGE=$(mktemp -d "$ROOT/.custom-stage-XXXXXX")
for f in "$MANIFEST" "$MANIFEST.sig" "$BINARY" install-custom.sh; do
	[ -f "$BUNDLE/$f" ] || die "$BUNDLE/$f is missing"
	cp "$BUNDLE/$f" "$STAGE/$f"
done
# A download --upgrade verified and handed over: its copy is now in STAGE.
case "$BUNDLE" in "$ROOT"/.custom-dl-*) rm -rf "$BUNDLE" ;; esac
field() { sed -n "s/^$1 //p" "$STAGE/$MANIFEST"; }

if [ "$STATE" = custom ]; then
	# The installed, already trusted binary verifies its successor with the
	# keys compiled into it (and refuses an older release unless allowed).
	"$BIN" verify-release "$STAGE/$MANIFEST" ${DOWNGRADE:+--allow-downgrade} >/dev/null ||
		refuse "the installed agent ($INSTALLED_VERSION) refused this release (above)"
	say "verified by the installed agent ($INSTALLED_VERSION)"
fi
if [ "$STATE" != custom ] || [ -n "$FIRST" ]; then
	# Nothing on this machine can verify yet, or the bootstrap asked for its
	# anchor to be checked as well: a key obtained independently of any hub.
	[ -n "$FIRST" ] ||
		refuse "the Linux 增强版 edition is not installed here; a first install needs --first-install with --trust-key and --fingerprint (see custom/LINUX.md)"
	if [ -n "$TRUST_KEY" ]; then
		command -v openssl >/dev/null || die "openssl is not installed; verify on another machine and pass --manifest-sha256"
		# The key file may have come from anywhere; only the fingerprint
		# recorded independently by the owner makes it trusted.
		echo "$FINGERPRINT" | grep -Eqx '[0-9a-f]{64}' ||
			die "--trust-key needs --fingerprint: the key's full SHA-256 as you recorded it at the key ceremony"
		FP=$(openssl pkey -pubin -in "$TRUST_KEY" -outform DER 2>/dev/null | tail -c 32 | sha256sum | cut -d' ' -f1)
		[ "$FP" = "$FINGERPRINT" ] || refuse "$TRUST_KEY is not the key you recorded (its fingerprint is $FP)"
		ID=$(echo "$FP" | cut -c1-16)
		{ [ -n "$ID" ] && [ "$ID" = "$(field key)" ]; } || refuse "the manifest names key $(field key), not $TRUST_KEY ($ID)"
		openssl pkeyutl -verify -pubin -inkey "$TRUST_KEY" -rawin -in "$STAGE/$MANIFEST" \
			-sigfile "$STAGE/$MANIFEST.sig" >/dev/null 2>&1 || refuse "the manifest's signature does not verify with $TRUST_KEY"
		say "signature verified with key $ID"
	elif [ -n "$MANIFEST_SHA" ]; then
		[ "$(sha "$STAGE/$MANIFEST")" = "$MANIFEST_SHA" ] ||
			refuse "the manifest is not the one verified elsewhere (SHA-256 differs)"
		say "manifest matches the SHA-256 verified on another machine"
	else
		die "--first-install needs --trust-key FILE --fingerprint HEX, or --manifest-sha256 HEX"
	fi
	# The canonical layout, line by line: ten lines, exactly one binary entry
	# for this machine and one installer entry, nothing duplicated or added.
	awk -v b="$BINARY" '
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
		END { exit (bad || n != 10) }' "$STAGE/$MANIFEST" ||
		refuse "not a manifest this installer knows (exactly one binary and one installer entry, in the canonical layout)"
	[ "$(field name)" = "$NAME" ] || refuse "the manifest is not for $NAME"
	[ "$(field edition)" = "$EDITION_EXPECTED" ] || refuse "the manifest is for edition $(field edition)"
	[ "$(field arch)" = "$ARCH" ] || refuse "the manifest is for $(field arch), this machine is $ARCH"
	# Each file the manifest names, by size and hash, in the manifest's order.
	sed -n 's/^file //p' "$STAGE/$MANIFEST" | {
		n=0
		while read -r fname size hash; do
			n=$((n + 1))
			[ -f "$STAGE/$fname" ] || refuse "$fname is not in the release"
			[ "$(wc -c <"$STAGE/$fname" | tr -d ' ')" = "$size" ] || refuse "$fname has the wrong size"
			[ "$(sha "$STAGE/$fname")" = "$hash" ] || refuse "$fname does not match the manifest"
		done
		[ "$n" = 2 ] || refuse "the manifest names $n files, not 2"
	}
fi
NEW_VERSION=$(field version)
[ -z "$WANT_VERSION" ] || [ "$NEW_VERSION" = "$WANT_VERSION" ] ||
	refuse "this release is $NEW_VERSION, not the requested $WANT_VERSION"

# The new binary checks the same release with its own keys before it is
# installed: a release it could not verify would leave no way to upgrade it.
chmod 0755 "$STAGE/$BINARY"
"$STAGE/$BINARY" verify-release "$STAGE/$MANIFEST" --installed-version "${INSTALLED_VERSION:-0.0.0.0}" \
	${DOWNGRADE:+--allow-downgrade} >/dev/null || refuse "the new binary does not accept its own release"

# ---- what to change ----

TOKEN=""
if [ -n "$TOKEN_FILE" ]; then
	TOKEN=$(head -n 1 "$TOKEN_FILE" | tr -d '\r\n')
	# A plain class and a length test: BusyBox grep refuses bounds above 255.
	echo "$TOKEN" | grep -Eqx '[A-Za-z0-9_-]+' && [ "${#TOKEN}" -ge 8 ] && [ "${#TOKEN}" -le 256 ] ||
		die "--token-file does not hold a node token"
fi
CUR_SERVER=$(env_value MONITOR_SERVER)
CUR_TOKEN=$(env_value MONITOR_TOKEN)
if [ "$STATE" = none ]; then
	[ -n "$SERVER" ] && [ -n "$TOKEN" ] ||
		refuse "no agent is installed here: a fresh install needs the hub address and the node's token (the panel's installation command carries both)"
	[ "$INIT" != none ] || refuse "neither systemd nor OpenRC runs on this machine"
else
	[ -n "$CUR_SERVER" ] && [ -n "$CUR_TOKEN" ] ||
		refuse "$ENV_FILE holds no hub address and token; reinstall the official agent with the panel's command first"
	check_hardening ||
		refuse "the service definition lacks its sandbox (User=monitor-agent, NoNewPrivileges, ProtectSystem=strict, ...); reinstall the official agent to restore it first"
	# Never moved silently to another hub or another node.
	if [ -n "$SERVER" ] && [ "$SERVER" != "${CUR_SERVER%/}" ]; then
		refuse "this machine reports to ${CUR_SERVER%/}, not $SERVER. To move it, uninstall the agent first (install.sh --uninstall), then install it from the other hub"
	fi
	if [ -n "$TOKEN" ] && [ "$TOKEN" != "$CUR_TOKEN" ] && [ -z "$REPLACE_TOKEN" ]; then
		refuse "this machine already holds another node token (…${CUR_TOKEN#"${CUR_TOKEN%????}"}). If the credential was just reissued in the panel, or this machine is meant to become that node, confirm with --replace-token"
	fi
fi
TOKEN_CHANGE=""
[ -z "$TOKEN" ] || [ "$STATE" = none ] || [ "$TOKEN" = "$CUR_TOKEN" ] || TOKEN_CHANGE=1
INTERVAL_CHANGE=""
[ -z "$INTERVAL" ] || [ "$INTERVAL" = "$(unit_interval)" ] || INTERVAL_CHANGE=1
IFACE_CHANGE=""
[ -z "$IFACE_SET" ] || [ "$IFACE" = "$(env_value MONITOR_IFACE)" ] || IFACE_CHANGE=1
# The official installer writes the identity, the unit and the env file; it
# runs for a fresh install and wherever one of those is asked to change.
# Otherwise the binary alone is replaced and everything else stays as it is.
OFFICIAL=""
[ "$STATE" != none ] && [ -z "$TOKEN_CHANGE$INTERVAL_CHANGE$IFACE_CHANGE" ] || OFFICIAL=1

if [ -n "$EXPOSURE" ]; then
	TARGET_EXPOSURE=$EXPOSURE
elif [ "$STATE" = custom ]; then
	TARGET_EXPOSURE=$(exposure_now)
else
	TARGET_EXPOSURE=on
fi
SAME_BINARY=""
[ "$STATE" != custom ] || [ "$(sha "$BIN")" != "$(sha "$STAGE/$BINARY")" ] || SAME_BINARY=1
CUR_EXPOSURE=$(exposure_now)
[ "$STATE" = custom ] || CUR_EXPOSURE=off

case "$STATE" in
none) PLAN="fresh install of $NEW_VERSION ($EDITION_EXPECTED)" ;;
official) PLAN="official agent -> $NEW_VERSION ($EDITION_EXPECTED)" ;;
custom)
	if [ -n "$ROLLBACK" ]; then PLAN="rollback $INSTALLED_VERSION -> $NEW_VERSION"
	elif [ -n "$SAME_BINARY" ]; then PLAN="$NEW_VERSION already installed"
	else PLAN="$INSTALLED_VERSION -> $NEW_VERSION"; fi ;;
esac
[ -z "$TOKEN_CHANGE" ] || PLAN="$PLAN; new node token"
[ -z "$INTERVAL_CHANGE" ] || PLAN="$PLAN; interval $INTERVAL s"
[ -z "$IFACE_CHANGE" ] || PLAN="$PLAN; interfaces '${IFACE}'"
[ "$CUR_EXPOSURE" = "$TARGET_EXPOSURE" ] || PLAN="$PLAN; exposure collection $CUR_EXPOSURE -> $TARGET_EXPOSURE"

if [ -n "$SAME_BINARY" ] && [ -z "$OFFICIAL" ] && [ "$CUR_EXPOSURE" = "$TARGET_EXPOSURE" ] && [ -f "$KEEP/current/$MANIFEST" ]; then
	say "$NEW_VERSION ($EDITION_EXPECTED) is installed and nothing differs; nothing to do"
	status
	exit 0
fi
if [ -n "$OFFICIAL" ]; then
	# Written out and checked before anything changes.
	official_installer >"$STAGE/official-install.sh"
	[ "$(sha "$STAGE/official-install.sh")" = "$OFFICIAL_INSTALL_SHA256" ] ||
		refuse "the official installer embedded in this release is not the reviewed one (SHA-256 differs)"
fi
if [ -n "$DRY" ]; then
	say "dry run, every check passed; would do: $PLAN"
	exit 0
fi
say "$PLAN"

# ---- the change ----

# From here until the agent is proven, a signal must not leave a stopped
# agent behind; the transaction directory is the record a later run restores.
trap '' HUP INT TERM
T0=$(date +%s)
N0=$(log_lines)
if [ -n "$OFFICIAL" ]; then
	begin "$([ "$STATE" = none ] && echo fresh || echo official)"
	cp "$STAGE/official-install.sh" "$TXN/official-install.sh"
	if [ "$STATE" = none ] || [ -n "$TOKEN_CHANGE" ]; then
		set -- --server "${SERVER:-${CUR_SERVER%/}}" --token "$TOKEN"
	else
		set -- --upgrade
	fi
	[ -z "$INTERVAL" ] || set -- "$@" --interval "$INTERVAL"
	[ -z "$IFACE_SET" ] || set -- "$@" --iface "$IFACE"
	say "running the official installer embedded in this signed release, with the verified binary"
	if ! sh "$TXN/official-install.sh" "$@" --binary "$STAGE/$BINARY"; then
		if [ "$STATE" = none ]; then
			sh "$TXN/official-install.sh" --uninstall >/dev/null 2>&1 || true
			rm -rf "$TXN" "$KEEP"
			die "the installation failed (above); nothing is left installed"
		fi
		restore_saved
		service_restart >/dev/null 2>&1 || true
		rm -rf "$TXN"
		die "the installation failed (above); the previous agent and its configuration are back in place"
	fi
	# The official installer starts the agent without MONITOR_EXPOSURE.
	if [ "$TARGET_EXPOSURE" = on ]; then
		set_exposure on
		service_restart || true
	fi
else
	begin swap
	service_stop
	cp "$STAGE/$BINARY" "$BIN.new"
	chmod 0755 "$BIN.new"
	mv -f "$BIN.new" "$BIN"
	[ "$CUR_EXPOSURE" = "$TARGET_EXPOSURE" ] || set_exposure "$TARGET_EXPOSURE"
	service_restart || true
fi

# A binary that does not start, or is not the release just verified, is
# replaced by what ran before; a fresh install is removed entirely.
if ! running || [ "$(installed_info)" != "$NEW_VERSION $EDITION_EXPECTED" ]; then
	if [ "$(cat "$TXN/phase")" = fresh ]; then
		sh "$TXN/official-install.sh" --uninstall >/dev/null 2>&1 || true
		rm -rf "$TXN" "$KEEP"
		die "the new agent did not start; nothing is left installed. See: journalctl -u monitor-agent, or $LOG_FILE"
	fi
	restore_saved
	service_restart >/dev/null 2>&1 || true
	rm -rf "$TXN"
	die "the new agent did not start; the previous agent and its configuration are back in place and were restarted"
fi
trap 'exit 1' HUP INT TERM

# Keep this release, and the one before it, for --rollback.
phase rotating
mkdir -p "$KEEP"
chmod 0700 "$KEEP"
if [ -n "$ROLLBACK" ]; then
	# The two kept releases trade places, so a second --rollback undoes the first.
	rm -rf "$KEEP/swap"
	mv "$KEEP/current" "$KEEP/swap"
	mv "$KEEP/previous" "$KEEP/current"
	mv "$KEEP/swap" "$KEEP/previous"
elif [ -f "$KEEP/current/$MANIFEST" ] && [ "$(sed -n 's/^version //p' "$KEEP/current/$MANIFEST")" = "$NEW_VERSION" ]; then
	cp "$STAGE/$MANIFEST" "$STAGE/$MANIFEST.sig" "$STAGE/$BINARY" "$STAGE/install-custom.sh" "$KEEP/current/"
else
	rm -rf "$KEEP/.new"
	mkdir "$KEEP/.new"
	cp "$STAGE/$MANIFEST" "$STAGE/$MANIFEST.sig" "$STAGE/$BINARY" "$STAGE/install-custom.sh" "$KEEP/.new/"
	finish_rotation
fi
rm -rf "$TXN"

say "monitor-agent $NEW_VERSION ($EDITION_EXPECTED) installed"
# The state as it is now, not as it was read before the change.
detect
status
if ! connected_since "$T0" "$N0"; then
	say "the agent runs, but its connection to the hub was not seen within ${CONNECT_WAIT}s; check the panel, and the service log if it stays offline (not rolled back)"
	exit 3
fi
say "connected to the hub"
exit 0
