#!/bin/sh
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
target=aarch64-apple-darwin
if [ "${CRATEZIP_TARGET:-$target}" != "$target" ]; then
    echo "macOS packaging requires Apple Silicon (aarch64-apple-darwin)." >&2
    exit 2
fi
cargo build --locked --release --target "$target" --bin cratezip
binary="${CARGO_TARGET_DIR:-target}/$target/release/cratezip"
bundle="${CRATEZIP_APP_BUNDLE:-$PWD/dist/CrateZip.app}"
mkdir -p "$bundle/Contents/MacOS"
if [ "$(lipo -archs "$binary")" != arm64 ]; then
    echo "Refusing to package a non-arm64 macOS executable." >&2
    exit 1
fi
install -m 755 "$binary" "$bundle/Contents/MacOS/cratezip"
rm -f "$bundle/Contents/MacOS/seven-rust"
install -m 644 packaging/Info.plist "$bundle/Contents/Info.plist"
mkdir -p "$bundle/Contents/Resources/licenses"
install -m 644 packaging/CrateZip.icns "$bundle/Contents/Resources/CrateZip.icns"
install -m 644 LICENSE NOTICE "$bundle/Contents/Resources/licenses/"
install -m 644 LICENSE-MIT "$bundle/Contents/Resources/licenses/CrateZip-MIT.txt"
install -m 644 packaging/licenses/*.txt "$bundle/Contents/Resources/licenses/"
find "$bundle/Contents" -type f -exec sh -ec '
    for file do
        archs=$(lipo -archs "$file" 2>/dev/null) || continue
        if [ "$archs" != arm64 ]; then
            echo "Unexpected macOS bundle architecture ($archs): $file" >&2
            exit 1
        fi
    done
' sh {} +
codesign --force --sign - "$bundle"
printf 'Built %s\n' "$bundle"
