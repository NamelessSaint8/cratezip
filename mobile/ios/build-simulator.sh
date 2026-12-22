#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
out="${1:-$root/dist/CrateZip-iOS-Simulator.app}"
mkdir -p "$out/licenses"
install -m 644 LICENSE LICENSE-MIT NOTICE "$out/licenses/"
sdk="$(xcrun --sdk iphonesimulator --show-sdk-path)"
export IPHONEOS_DEPLOYMENT_TARGET=18.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
cargo rustc --locked --release --no-default-features --lib --target aarch64-apple-ios-sim --crate-type staticlib
lib="$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/libcratezip.a"
xcrun --sdk iphonesimulator swiftc -target arm64-apple-ios18.0-simulator -sdk "$sdk" -parse-as-library \
    -import-objc-header mobile/ios/CrateZipBridge.h mobile/ios/CrateZipApp.swift mobile/ios/ArchiveWorkflow.swift "$lib" -o "$out/CrateZip"
rm -f "$out/Seven"
cp mobile/ios/Info.plist "$out/Info.plist"
codesign --force --sign - "$out"
file "$out/CrateZip"
