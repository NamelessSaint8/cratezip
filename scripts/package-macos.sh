#!/bin/sh
set -eu

cd "$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)"
bundle="${CRATEZIP_APP_BUNDLE:-$PWD/dist/CrateZip.app}"
CRATEZIP_APP_BUNDLE="$bundle" ./scripts/bundle-macos.sh
version=$(/usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$bundle/Contents/Info.plist")
release="$PWD/dist/CrateZip-$version-macOS-arm64"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT HUP INT TERM
mkdir "$stage/installer" "$stage/portable"
ditto "$bundle" "$stage/portable/CrateZip.app"
plutil -remove NSServices "$stage/portable/CrateZip.app/Contents/Info.plist"
plutil -replace CFBundleIdentifier -string local.seven.rust.portable "$stage/portable/CrateZip.app/Contents/Info.plist"
codesign --force --sign - "$stage/portable/CrateZip.app"
ditto -c -k --keepParent "$stage/portable/CrateZip.app" "$release-portable.zip"

ditto "$bundle" "$stage/installer/CrateZip.app"
TMPDIR="$stage" pkgbuild --analyze --root "$stage/installer" "$stage/components.plist"
plutil -replace 0.BundleIsRelocatable -bool NO "$stage/components.plist"
TMPDIR="$stage" pkgbuild --root "$stage/installer" --install-location /Applications \
    --component-plist "$stage/components.plist" --identifier local.seven.rust \
    --version "$version" "$stage/CrateZip-component.pkg"
productbuild --synthesize --package "$stage/CrateZip-component.pkg" "$stage/Distribution"
python3 - "$stage/Distribution" <<'DIST'
import sys
from xml.etree import ElementTree as ET
path = sys.argv[1]
tree = ET.parse(path)
root = tree.getroot()
if root.find("title") is None:
    title = ET.Element("title")
    title.text = "CrateZip"
    root.insert(0, title)
options = root.find("options")
if options is None:
    options = ET.SubElement(root, "options")
options.set("hostArchitectures", "arm64")
domains = root.find("domains")
if domains is None:
    domains = ET.SubElement(root, "domains")
domains.attrib.update(
    enable_anywhere="true",
    enable_currentUserHome="true",
    enable_localSystem="true",
)
tree.write(path, encoding="utf-8", xml_declaration=True)
DIST
productbuild --distribution "$stage/Distribution" --package-path "$stage" "$stage/CrateZip.pkg"
mv "$stage/CrateZip.pkg" "$release.pkg"
