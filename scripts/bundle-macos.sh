#!/bin/sh
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
target_dir="${CARGO_TARGET_DIR:-target}"
if [ -n "${SEVEN_TARGET:-}" ]; then
    cargo build --locked --release --target "$SEVEN_TARGET" --bin seven-rust
    target_dir="$target_dir/$SEVEN_TARGET"
else
    cargo build --locked --release --bin seven-rust
fi
bundle="${SEVEN_APP_BUNDLE:-$PWD/dist/Seven.app}"
mkdir -p "$bundle/Contents/MacOS"
install -m 755 "$target_dir/release/seven-rust" "$bundle/Contents/MacOS/seven-rust"
install -m 644 packaging/Info.plist "$bundle/Contents/Info.plist"
codesign --force --sign - "$bundle"
printf 'Built %s\n' "$bundle"
