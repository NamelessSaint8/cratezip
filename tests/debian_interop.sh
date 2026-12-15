#!/usr/bin/env bash
set -euo pipefail
app="${1:?pass the absolute path to the CrateZip CLI}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir -p control-root data-root/usr/share
printf 'Package: synthetic-test\nVersion: 1.0\nArchitecture: all\nDescription: local extraction fixture\n' > control-root/control
printf 'payload produced by system TAR\n' > data-root/usr/share/fixture.txt
printf '2.0\n' > debian-binary
tar -cf control.tar -C control-root control
gzip -c control.tar > control.tar.gz
tar -cf data.tar -C data-root usr
bsdtar --format arsvr4 -cf fixture.deb debian-binary control.tar.gz data.tar
"$app" test fixture.deb
"$app" extract fixture.deb expanded
cmp control-root/control expanded/control/control
cmp data-root/usr/share/fixture.txt expanded/data/usr/share/fixture.txt
