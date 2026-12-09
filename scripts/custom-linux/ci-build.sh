#!/bin/sh
# Enhanced fork: what scripts/custom-linux/test-edition.sh needs, built for
# this machine's architecture (custom-ci only):
#   ci-build.sh WORK OFFICIAL_INSTALL_SH
# Two throwaway Ed25519 key pairs, made here and never kept; test-key builds
# reporting 1.3.0.<N> and 1.3.0.<N+1>; a production-key build; the official
# agent's latest release binary; the official installer; the custom installer
# published with custom-linux-v1.3.0.1.
set -eu
W=$1
mkdir -p "$W/v1" "$W/v2"
ARCH=$(uname -m)
T="$ARCH-unknown-linux-musl"
B="monitor-agent-custom-$T"
for k in key other; do
	openssl genpkey -algorithm ed25519 -out "$W/$k.pem"
	openssl pkey -in "$W/$k.pem" -pubout -out "$W/${k}pub.pem"
done
mv "$W/keypub.pem" "$W/pub.pem"
RAW=$(openssl pkey -pubin -in "$W/pub.pem" -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')
# ring compiles C for the musl target; host build scripts keep the default compiler.
eval "export CC_$(echo "$T" | tr - _)=musl-gcc"
MONITOR_TEST_RELEASE_KEYS=$RAW cargo build --release --locked --target "$T" --features test-keys
cp "target/$T/release/monitor-agent" "$W/v1/$B"
# The next revision, as a release would bump it.
N=$(sed -n 's/^pub const LINUX_REVISION: &str = "\(.*\)";/\1/p' src/custom/mod.rs)
cp src/custom/mod.rs "$W/mod.rs.orig"
sed -i "s/^pub const LINUX_REVISION: &str = \".*\";/pub const LINUX_REVISION: \&str = \"$((N + 1))\";/;
	s/^\(pub const AGENT_VERSION: &str = concat!(env!(\"CARGO_PKG_VERSION\"), \".\", \)\".*\");/\1\"$((N + 1))\");/" src/custom/mod.rs
MONITOR_TEST_RELEASE_KEYS=$RAW cargo build --release --locked --target "$T" --features test-keys
cp "target/$T/release/monitor-agent" "$W/v2/$B"
cp "$W/mod.rs.orig" src/custom/mod.rs
cargo build --release --locked --target "$T" --features custom-linux
cp "target/$T/release/monitor-agent" "$W/prod"
cargo build --release --locked --target "$T"
cp "target/$T/release/monitor-agent" "$W/fork-default"
curl -fsSL -o "$W/official" "https://github.com/monitor-probe/agent/releases/latest/download/monitor-agent-$T"
chmod +x "$W/official" "$W/prod" "$W/fork-default"
cp "$2" "$W/install.sh"
# The installer published with custom-linux-v1.3.0.1, as nodes installed from
# that release keep it: the migration from it is part of the lifecycle test.
curl -fsSL -o "$W/legacy-install-custom.sh" \
	https://github.com/AlanWalkBill123/agent/releases/download/custom-linux-v1.3.0.1/install-custom.sh
echo "113c8e9959563285c7bd23730802de1664ae949338e7e66c60cd3b35b1028905  $W/legacy-install-custom.sh" | sha256sum -c -
"$W/v1/$B" version
"$W/v2/$B" version
"$W/prod" version
for f in official fork-default prod v1/$B; do
	printf '%s %s bytes\n' "$f" "$(wc -c <"$W/$f" | tr -d ' ')"
done
