#!/bin/sh
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
arch=$(uname -m)
case "${SEVEN_TARGET:-}" in
    "") ;;
    aarch64-apple-darwin) arch=arm64 ;;
    x86_64-apple-darwin) arch=x86_64 ;;
    *) echo "Unsupported macOS target: $SEVEN_TARGET" >&2; exit 2 ;;
esac
bundle="${SEVEN_APP_BUNDLE:-$PWD/dist/Seven.app}"
if [ -n "${SEVEN_TARGET:-}" ] && [ -z "${SEVEN_APP_BUNDLE:-}" ]; then
    bundle="$PWD/dist/$arch/Seven.app"
fi
SEVEN_APP_BUNDLE="$bundle" ./scripts/bundle-macos.sh
version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$bundle/Contents/Info.plist")
release="$PWD/dist/Seven-$version-macOS-$arch"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
mkdir "$stage/installer" "$stage/portable"
ditto "$bundle" "$stage/portable/Seven.app"
plutil -remove NSServices "$stage/portable/Seven.app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string local.seven.rust.portable "$stage/portable/Seven.app/Contents/Info.plist"
codesign --force --sign - "$stage/portable/Seven.app"
ditto -c -k --keepParent "$stage/portable/Seven.app" "$release-portable.zip"

ditto "$bundle" "$stage/installer/Seven.app"
TMPDIR="$stage" pkgbuild --analyze --root "$stage/installer" "$stage/components.plist"
plutil -replace 0.BundleIsRelocatable -bool NO "$stage/components.plist"
TMPDIR="$stage" pkgbuild --root "$stage/installer" --install-location /Applications \
    --component-plist "$stage/components.plist" --identifier local.seven.rust \
    --version "$version" "$stage/Seven.pkg"
mv "$stage/Seven.pkg" "$release.pkg"
