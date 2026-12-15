#!/usr/bin/env bash
# Independently round-trip synthetic inputs with system tools and 7-Zip.
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
cd "$repo"
cargo build --locked --no-default-features --bin seven-rust
app="${CARGO_TARGET_DIR:-target}/debug/seven-rust"
case "$app" in /*) ;; *) app="$repo/$app";; esac
for tool in tar gzip bzip2 xz zstd 7zz; do command -v "$tool" >/dev/null; done
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
mkdir payload
printf 'CrateZip synthetic fixture\nSecond line\n' > payload/one.txt
printf 'second file\n' > payload/two.txt
tar -cf reference.tar payload
for entry in 'gz gzip' 'bz2 bzip2' 'xz xz' 'lz xz' 'zst zstd'; do
    read -r ext tool <<< "$entry"
    if [[ "$ext" == lz ]]; then
        encode=(xz --format=lzip --stdout)
        decode=(xz --format=lzip --decompress --stdout)
        # XZ Utils can decode LZIP, but bsdtar supplies a distinct encoder.
        tar --lzip -cf "reference.tar.$ext" payload
    else
        encode=("$tool" -c)
        decode=("$tool" -d -c)
        "${encode[@]}" reference.tar > "reference.tar.$ext"
        "${encode[@]}" payload/one.txt > "one.txt.$ext"
        "$app" test "one.txt.$ext"
        "$app" extract "one.txt.$ext" "raw-reference-$ext"
        cmp payload/one.txt "raw-reference-$ext/one.txt"
    fi
    "$app" list "reference.tar.$ext" | grep -F payload/one.txt
    "$app" test "reference.tar.$ext"
    "$app" extract "reference.tar.$ext" "reference-$ext"
    diff -r payload "reference-$ext/payload"

    "$app" create "cratezip.tar.$ext" payload
    mkdir "cratezip-$ext"
    "${decode[@]}" "cratezip.tar.$ext" | tar -xf - -C "cratezip-$ext"
    diff -r payload "cratezip-$ext/payload"
    "$app" create "cratezip.txt.$ext" payload/one.txt
    "${decode[@]}" "cratezip.txt.$ext" | cmp payload/one.txt -
done
"$app" create cratezip.tar payload
7zz t cratezip.tar >/dev/null
"$app" extract reference.tar plain-reference
diff -r payload plain-reference/payload

# Read-only LZMA-Alone is emitted here with the independent xz utility.
xz --format=lzma --stdout payload/one.txt > one.txt.lzma
"$app" test one.txt.lzma
"$app" extract one.txt.lzma lzma-reference
cmp payload/one.txt lzma-reference/one.txt
# RAR5 samples are produced by a tool outside the app's decoder.
7zz t -pSYNTHETIC "$repo/tests/fixtures/rar/numbered.part1.rar" >/dev/null
if [[ -n "${RAR_REFERENCE:-}" ]]; then
    "$RAR_REFERENCE" t -idq -pSYNTHETIC "$repo/tests/fixtures/rar/headers-encrypted.rar"
fi
echo "Cross-tool checks passed."
