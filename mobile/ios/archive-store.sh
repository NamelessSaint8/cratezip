#!/usr/bin/env bash
set -euo pipefail

archive="${1:?Provide a new .xcarchive path}"
: "${CRATEZIP_BUNDLE_ID:?Set the App Store bundle identifier}"
: "${CRATEZIP_VERSION:?Set the App Store version}"
: "${CRATEZIP_BUILD:?Set the App Store build number}"
mkdir -p "$(dirname "$archive")"
archive="$(cd "$(dirname "$archive")" && pwd)/$(basename "$archive")"
if [[ -e "$archive" ]]; then
    echo "Archive already exists: $archive" >&2
    exit 1
fi

root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
export IPHONEOS_DEPLOYMENT_TARGET=18.0
cargo rustc --locked --release --no-default-features --lib --target aarch64-apple-ios --crate-type staticlib

work="$(mktemp -d "${TMPDIR:-/tmp}/cratezip-ios-store.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/App"
cp mobile/ios/{CrateZipApp.swift,ArchiveWorkflow.swift,CrateZipBridge.h} "$work/App/"
cp -R mobile/ios/store/{Info.plist,Assets.xcassets} "$work/App/"
cp packaging/PrivacyInfo.xcprivacy "$work/App/"
mkdir "$work/App/Licenses"
cp LICENSE LICENSE-MIT NOTICE "$work/App/Licenses/"
cp mobile/ios/store/project.yml "$work/"
cp "$CARGO_TARGET_DIR/aarch64-apple-ios/release/libcratezip.a" "$work/"
cd "$work"
xcodegen generate

signing=(CODE_SIGNING_ALLOWED=NO)
if [[ -n "${CRATEZIP_APPLE_TEAM:-}" ]]; then
    signing=(CODE_SIGN_STYLE=Automatic "DEVELOPMENT_TEAM=$CRATEZIP_APPLE_TEAM")
    if [[ "${CRATEZIP_ALLOW_PROVISIONING_UPDATES:-0}" == 1 ]]; then
        signing+=(-allowProvisioningUpdates)
    fi
fi
xcodebuild -project CrateZip.xcodeproj -scheme CrateZip -destination 'generic/platform=iOS' \
    -archivePath "$archive" "${signing[@]}" "PRODUCT_BUNDLE_IDENTIFIER=$CRATEZIP_BUNDLE_ID" \
    "MARKETING_VERSION=$CRATEZIP_VERSION" "CURRENT_PROJECT_VERSION=$CRATEZIP_BUILD" archive
