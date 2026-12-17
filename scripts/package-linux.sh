#!/bin/sh
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
cargo build --locked --release --bins
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
name="CrateZip-$version-Linux-$(uname -m)"
mkdir -p "$stage/$name/bin" "$stage/$name/licenses" dist
install -m 755 "${CARGO_TARGET_DIR:-target}/release/cratezip-gui" "$stage/$name/bin/cratezip-gui"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/cratezip" "$stage/$name/bin/cratezip"
install -m 644 README.md "$stage/$name/README.md"
install -m 644 LICENSE NOTICE "$stage/$name/licenses/"
install -m 644 LICENSE-MIT "$stage/$name/licenses/CrateZip-MIT.txt"
install -m 644 packaging/licenses/*.txt "$stage/$name/licenses/"
tar -czf "dist/$name-portable.tar.gz" -C "$stage" "$name"

install -m 755 packaging/install-linux.py "$stage/$name/install.py"
install -m 644 packaging/CrateZip.png "$stage/$name/CrateZip.png"
tar -czf "dist/$name-installer.tar.gz" -C "$stage" "$name"
