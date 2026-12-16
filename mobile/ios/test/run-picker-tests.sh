#!/usr/bin/env bash
set -euo pipefail
device="${1:?Provide the UUID of a dedicated iPad Simulator}"
lab="${2:?Provide a new directory for the test project and results}"
mkdir "$lab"
lab="$(cd "$lab" && pwd)"
root="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$root"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
export IPHONEOS_DEPLOYMENT_TARGET=18.0
cargo rustc --locked --release --no-default-features --lib --target aarch64-apple-ios-sim --crate-type staticlib

mkdir "$lab/App" "$lab/Tests"
cp mobile/ios/{SevenApp.swift,ArchiveWorkflow.swift,Info.plist} "$lab/App/"
cp mobile/ios/test/PickerTests.swift "$lab/Tests/"
cp mobile/ios/test/project.yml "$lab/"
cp "$CARGO_TARGET_DIR/aarch64-apple-ios-sim/release/libseven_rust.a" "$lab/"
/usr/libexec/PlistBuddy -c 'Set :CFBundleExecutable $(EXECUTABLE_NAME)' "$lab/App/Info.plist"
python3 scripts/generate-mobile-fixture.py "$lab/fixture"

cd "$lab"
xcodegen generate
xcrun simctl bootstatus "$device" -b
options=(-project Phase6Mobile.xcodeproj -scheme Phase6Mobile -destination "platform=iOS Simulator,id=$device"
         -derivedDataPath "$lab/DerivedData" -parallel-testing-enabled NO)
xcodebuild "${options[@]}" build-for-testing

app="$lab/DerivedData/Build/Products/Debug-iphonesimulator/Phase6Mobile.app"
xcrun simctl install "$device" "$app"
data="$(xcrun simctl get_app_container "$device" local.seven.prototype data)"
fixtures="$data/Documents/Phase6-Fixture"
if [[ -d "$fixtures" ]]; then
  for input in complete missing-middle create manifest.json; do
    diff -r "$lab/fixture/$input" "$fixtures/$input"
  done
else
  mkdir -p "$fixtures"
  cp -R "$lab/fixture/." "$fixtures/"
fi
xcodebuild "${options[@]}" -resultBundlePath "$lab/Phase6.xcresult" test-without-building
