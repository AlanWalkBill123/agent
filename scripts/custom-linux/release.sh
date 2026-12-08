#!/bin/sh
# Enhanced fork: manifests of the custom Linux edition (custom/LINUX.md).
#
#   release.sh manifest DIR ARCH VERSION COMMIT BUILT KEY_ID [EDITION]
#       Writes DIR/monitor-agent-custom-ARCH.manifest for the binary and
#       install-custom.sh already in DIR. Unsigned: the owner signs it offline.
#   release.sh verify DIR ARCH PUBLIC_KEY.pem [EDITION]
#       Checks DIR/…manifest.sig with openssl and every file against the
#       manifest, as the publish workflow and a first install do.
#   release.sh key-id PUBLIC_KEY.pem
#       The id manifests name: the first 16 hex digits of SHA-256(raw key).
#   release.sh fingerprint PUBLIC_KEY.pem
#       The full SHA-256 of the raw key, which the owner records independently.
#   release.sh check DIR ARCH [EDITION]
#       Before signing: the manifest's name, edition and architecture, and
#       every file it names against its size and hash. No signature needed.
#
# The manifest layout is fixed by src/custom/release.rs (`Manifest::render`);
# the agent refuses anything else, so a mistake here fails verification.
set -eu

NAME="monitor-agent-custom"

die() {
	echo "release.sh: $*" >&2
	exit 1
}

entry() {
	printf 'file %s %s %s\n' "$1" "$(wc -c <"$2/$1" | tr -d ' ')" "$(sha256sum "$2/$1" | cut -d' ' -f1)"
}

fingerprint() {
	openssl pkey -pubin -in "$1" -outform DER | tail -c 32 | sha256sum | cut -d' ' -f1
}

key_id() {
	fingerprint "$1" | cut -c1-16
}

# The manifest's fields and files, without its signature.
check_files() {
	m="$1/$NAME-$2.manifest"
	[ "$(sed -n 's/^name //p' "$m")" = "$NAME" ] || die "$m: wrong name"
	[ "$(sed -n 's/^edition //p' "$m")" = "$3" ] || die "$m: wrong edition"
	[ "$(sed -n 's/^arch //p' "$m")" = "$2" ] || die "$m: wrong architecture"
	[ "$(sed -n 's/^file //p' "$m" | wc -l | tr -d ' ')" = 2 ] || die "$m: not two files"
	sed -n 's/^file //p' "$m" | while read -r f size sha; do
		[ "$(wc -c <"$1/$f" | tr -d ' ')" = "$size" ] || die "$f: wrong size"
		[ "$(sha256sum "$1/$f" | cut -d' ' -f1)" = "$sha" ] || die "$f: wrong SHA-256"
	done
}

case "${1:-}" in
manifest)
	[ $# -ge 7 ] || die "manifest DIR ARCH VERSION COMMIT BUILT KEY_ID [EDITION]"
	dir=$2 arch=$3 version=$4 commit=$5 built=$6 key=$7 edition=${8:-custom-linux}
	case "$arch" in x86_64 | aarch64) ;; *) die "arch is x86_64 or aarch64" ;; esac
	echo "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+' || die "version is four numbers"
	echo "$commit" | grep -Eqx '[0-9a-f]{40}' || die "commit is a full commit id"
	echo "$key" | grep -Eqx '[0-9a-f]{16}' || die "key id is 16 hex digits"
	bin="$NAME-$arch-unknown-linux-musl"
	[ -f "$dir/$bin" ] && [ -f "$dir/install-custom.sh" ] || die "$dir needs $bin and install-custom.sh"
	{
		echo "monitor-agent-manifest 1"
		echo "name $NAME"
		echo "edition $edition"
		echo "version $version"
		echo "arch $arch"
		entry "$bin" "$dir"
		entry install-custom.sh "$dir"
		echo "commit $commit"
		echo "built $built"
		echo "key $key"
	} >"$dir/$NAME-$arch.manifest"
	;;
verify)
	[ $# -ge 4 ] || die "verify DIR ARCH PUBLIC_KEY.pem [EDITION]"
	dir=$2 arch=$3 pem=$4 edition=${5:-custom-linux}
	m="$dir/$NAME-$arch.manifest"
	[ "$(wc -c <"$m.sig" | tr -d ' ')" = 64 ] || die "$m.sig is not a 64-byte Ed25519 signature"
	openssl pkeyutl -verify -pubin -inkey "$pem" -rawin -in "$m" -sigfile "$m.sig" >/dev/null ||
		die "$m: the signature does not verify with $pem"
	[ "$(sed -n 's/^key //p' "$m")" = "$(key_id "$pem")" ] || die "$m names another key"
	check_files "$dir" "$arch" "$edition"
	echo "verified $m with key $(key_id "$pem")"
	;;
check)
	[ $# -ge 3 ] || die "check DIR ARCH [EDITION]"
	check_files "$2" "$3" "${4:-custom-linux}"
	echo "$2/$NAME-$3.manifest: name, edition, architecture and both files match"
	;;
key-id)
	key_id "$2"
	;;
fingerprint)
	fingerprint "$2"
	;;
*)
	die "usage: release.sh manifest|verify|key-id …"
	;;
esac
