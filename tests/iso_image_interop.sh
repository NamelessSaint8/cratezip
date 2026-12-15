#!/usr/bin/env bash
set -euo pipefail
app="${1:?pass the absolute path to the CrateZip CLI}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/src/NESTED"
printf 'ISO fixture\n' > "$work/src/NESTED/FILE.TXT"
hdiutil makehybrid -iso -o "$work/sample.iso" "$work/src"
"$app" list "$work/sample.iso" | grep -F 'NESTED/FILE.TXT'
"$app" test "$work/sample.iso"
"$app" extract "$work/sample.iso" "$work/out"
7zz x -y "-o$work/ref" "$work/sample.iso" >/dev/null
cmp "$work/src/NESTED/FILE.TXT" "$work/out/NESTED/FILE.TXT"
cmp "$work/ref/NESTED/FILE.TXT" "$work/out/NESTED/FILE.TXT"
