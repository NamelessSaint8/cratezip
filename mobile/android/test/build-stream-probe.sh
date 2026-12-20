#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
output="${1:?Provide an output APK path}"
if [[ "$output" != /* ]]; then output="$PWD/$output"; fi
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
tools="$sdk/build-tools/${ANDROID_BUILD_TOOLS_VERSION:-36.0.0}"
platform="$sdk/platforms/android-35/android.jar"
target="${CARGO_TARGET_DIR:-$root/target}"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/classes" "$stage/dex" "$(dirname "$output")"
javac --release 8 -cp "$platform" -d "$stage/classes" \
  "$root/mobile/android/MobileStreams.java" "$root/mobile/android/ArchiveJob.java" "$root/mobile/android/DocumentStore.java" \
  "$root/mobile/android/test/StreamProbe.java" "$root/mobile/android/test/PipeProvider.java"
"$tools/d8" --min-api 26 --lib "$platform" --output "$stage/dex" "$stage"/classes/dev/seven/prototype/*.class
"$tools/aapt2" link --manifest "$root/mobile/android/test/AndroidManifest.xml" -I "$platform" -o "$stage/raw.apk"
(cd "$stage/dex" && zip -0q ../raw.apk classes.dex)
mkdir -p "$stage/lib/arm64-v8a"
install -m 755 "$target/aarch64-linux-android/release/cratezip" "$stage/lib/arm64-v8a/libcratezip_cli.so"
(cd "$stage" && zip -0q raw.apk lib/arm64-v8a/libcratezip_cli.so)
"$tools/zipalign" -P 16 -f 4 "$stage/raw.apk" "$stage/aligned.apk"
keytool -genkeypair -alias stream-preview -keyalg RSA -keysize 2048 -validity 7 \
  -keystore "$stage/probe.p12" -storetype PKCS12 -storepass preview-only -dname "CN=CrateZip local stream probe" >/dev/null 2>&1
"$tools/apksigner" sign --ks "$stage/probe.p12" --ks-pass pass:preview-only --out "$output" "$stage/aligned.apk"
"$tools/apksigner" verify "$output"
