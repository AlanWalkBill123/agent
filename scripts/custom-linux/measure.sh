#!/bin/sh
# Enhanced fork (Phase 11): what one exposure collection costs, measured as
# the service would run it (custom-ci only, as root on a disposable runner):
#   measure.sh AGENT_BINARY
# For each load: wall time and CPU of `exposure-check` under every directive
# of the unit (64 MB memory cap included), its peak RSS, rows read, endpoints
# kept, status and bytes on the wire. Loads: idle; 500 TCP + 500 UDP
# listeners; the same + 20,000 established loopback connections; 1,000 TCP +
# 1,000 UDP listeners (over the 1,024 cap). Test sockets are closed afterwards.
set -eu
BIN=$1
cp "$BIN" /usr/local/bin/monitor-agent-measure
chmod 0755 /usr/local/bin/monitor-agent-measure
id -u monitor-agent >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin monitor-agent
run() {
	label=$1
	shift
	out=$(systemd-run --quiet --wait --pipe --collect -p User=monitor-agent -p NoNewPrivileges=yes \
		-p RestrictSUIDSGID=yes -p ProtectSystem=strict -p ProtectHome=yes -p PrivateTmp=yes -p PrivateDevices=yes \
		-p "RestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX" -p MemoryMax=64M \
		/usr/bin/time -f 'TIME %e %U %S %M' /usr/local/bin/monitor-agent-measure exposure-check 2>&1 >"/tmp/m.json")
	stat=$(echo "$out" | sed -n 's/^\([0-9]*\) endpoints, status \([a-z_]*\), \([0-9]*\) bytes on the wire, \([0-9]*\) us$/\1 \2 \3 \4/p')
	t=$(echo "$out" | sed -n 's/^TIME //p')
	rows=$(grep -o '"rows":[0-9]*' /tmp/m.json | cut -d: -f2)
	set -- $stat
	set -- "$@" $t
	printf '| %s | %s | %s | %s | %s ms | %s ms | %s KiB | %s B |\n' "$label" "$rows" "$1" "$2" \
		"$(echo "$4" | awk '{printf "%.1f", $1/1000}')" "$(echo "$6 $7" | awk '{printf "%.0f", ($1+$2)*1000}')" "$8" "$3"
}
stress() { # listeners_tcp listeners_udp connections
	python3 -c '
import resource, socket, sys, time
resource.setrlimit(resource.RLIMIT_NOFILE, (65536, 65536))
n_tcp, n_udp, n_conn = map(int, sys.argv[1:4])
keep = []
for i in range(n_tcp):
    s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("0.0.0.0", 20000 + i)); s.listen(); keep.append(s)
for i in range(n_udp):
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); u.bind(("0.0.0.0", 24000 + i)); keep.append(u)
if n_conn:
    srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); srv.bind(("127.0.0.1", 19999)); srv.listen(4096); keep.append(srv)
    for i in range(n_conn):
        c = socket.create_connection(("127.0.0.1", 19999)); a, _ = srv.accept(); keep += [c, a]
open("/tmp/stress.ready", "w").close()
time.sleep(600)
' "$1" "$2" "$3" &
	SP=$!
	rm -f /tmp/stress.ready
	i=0
	until [ -f /tmp/stress.ready ]; do i=$((i + 1)); [ $i -lt 600 ] || { echo "stress did not start" >&2; exit 1; }; sleep 0.5; done
}
stop() {
	kill "$SP"
	wait "$SP" 2>/dev/null || true
}
echo "| Load | Rows read | Endpoints | Status | Collection (agent's own timer) | CPU | Peak RSS | Wire |"
echo "|---|---|---|---|---|---|---|---|"
run "idle runner"
stress 500 500 0
run "+500 TCP +500 UDP listeners"
stop
stress 500 500 20000
run "+500 +500 listeners, 20,000 established connections"
stop
stress 1000 1000 0
run "+1,000 TCP +1,000 UDP listeners (over the cap)"
stop
rm -f /usr/local/bin/monitor-agent-measure /tmp/m.json /tmp/stress.ready
