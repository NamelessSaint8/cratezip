#!/usr/bin/env bash
set -euo pipefail

out="${1:?Provide a new output directory}"
: "${CRATEZIP_BUNDLE_ID:?Set the Mac App Store bundle identifier}"
: "${CRATEZIP_VERSION:?Set the App Store version}"
: "${CRATEZIP_BUILD:?Set the App Store build number}"
app_identity="${CRATEZIP_MAC_APP_IDENTITY:--}"
installer_identity="${CRATEZIP_MAC_INSTALLER_IDENTITY:-}"
if [[ "$app_identity" == - && -n "$installer_identity" ]]; then
    echo 'An installer signed for the Mac App Store requires an app distribution identity.' >&2
    exit 1
fi

mkdir "$out"
out="$(cd "$out" && pwd)"
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
app="$out/CrateZip.app"
CRATEZIP_APP_BUNDLE="$app" CRATEZIP_MAC_APP_STORE=1 bash scripts/bundle-macos.sh
plist="$app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string "$CRATEZIP_BUNDLE_ID" "$plist"
plutil -replace CFBundleShortVersionString -string "$CRATEZIP_VERSION" "$plist"
plutil -replace CFBundleVersion -string "$CRATEZIP_BUILD" "$plist"
plutil -insert LSApplicationCategoryType -string public.app-category.utilities "$plist"
plutil -insert NSHumanReadableCopyright -string 'Copyright © CrateZip contributors' "$plist"
install -m 644 packaging/PrivacyInfo.xcprivacy "$app/Contents/Resources/"
if [[ -n "${CRATEZIP_MAC_PROVISIONING_PROFILE:-}" ]]; then
    install -m 644 "$CRATEZIP_MAC_PROVISIONING_PROFILE" "$app/Contents/embedded.provisionprofile"
fi

codesign --force --sign "$app_identity" --entitlements packaging/macos-store.entitlements "$app"
codesign --verify --strict "$app"
if [[ -n "$installer_identity" ]]; then
    productbuild --component "$app" /Applications --sign "$installer_identity" "$out/CrateZip.pkg"
    pkgutil --check-signature "$out/CrateZip.pkg"
fi
