#!/bin/sh
# Enhanced fork: puts the official installer's exact bytes into
# install-custom.sh, which is signed as a whole (it is named, with its SHA-256,
# in every custom Linux manifest). A fresh install of the Linux 增强版 edition
# then runs this reviewed copy, never an installer downloaded from a hub.
#
#   embed-official.sh INSTALL_SH [INSTALL_CUSTOM_SH]
#
# INSTALL_SH is the hub's install.sh (AlanWalkBill123/monitor, unchanged from
# upstream). Rerun it when the hub integrates an upstream install.sh change;
# custom-ci reports when the embedded copy and the hub's differ.
set -eu
src=$1
dst=${2:-$(dirname "$0")/install-custom.sh}
[ -f "$src" ] || { echo "embed-official.sh: no $src" >&2; exit 1; }
if grep -qx 'MONITOR_OFFICIAL_INSTALL_SH' "$src"; then
	echo "embed-official.sh: $src contains the heredoc delimiter" >&2
	exit 1
fi
sum=$(sha256sum "$src" | cut -d' ' -f1)
tmp=$(mktemp "$dst.XXXXXX")
awk -v src="$src" -v sum="$sum" '
function emit() {
	print "# ---- BEGIN OFFICIAL INSTALLER (scripts/custom-linux/embed-official.sh; do not edit) ----"
	print "# The hub'"'"'s install.sh, byte for byte. Run only for a fresh install, or where"
	print "# the node token, interval or interfaces change, always with --binary and the"
	print "# custom binary verified above it."
	print "OFFICIAL_INSTALL_SHA256=\"" sum "\""
	print "official_installer() {"
	print "\tcat <<'"'"'MONITOR_OFFICIAL_INSTALL_SH'"'"'"
	while ((getline line < src) > 0) print line
	close(src)
	print "MONITOR_OFFICIAL_INSTALL_SH"
	print "}"
	print "# ---- END OFFICIAL INSTALLER ----"
}
/^# @@OFFICIAL_INSTALLER@@$/ { emit(); next }
/^# ---- BEGIN OFFICIAL INSTALLER/ { emit(); skip = 1; next }
skip && /^# ---- END OFFICIAL INSTALLER ----$/ { skip = 0; next }
skip { next }
{ print }
' "$dst" >"$tmp"
chmod --reference="$dst" "$tmp" 2>/dev/null || true
mv -f "$tmp" "$dst"
echo "embedded $src ($sum) into $dst"
