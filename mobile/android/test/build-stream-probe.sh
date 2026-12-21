#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../../.." && pwd)"
output="${1:?Provide an output APK path}"
if [[ "$output" != /* ]]; then output="$PWD/$output"; fi
coverage="${2:-}"
abi="${CRATEZIP_TEST_ABI:-arm64-v8a}"
case "$abi" in
  arm64-v8a) rust_target=aarch64-linux-android ;;
  x86_64) rust_target=x86_64-linux-android ;;
  *) echo "Unsupported test architecture: $abi" >&2; exit 1 ;;
esac
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
tools="$sdk/build-tools/${ANDROID_BUILD_TOOLS_VERSION:-36.0.0}"
platform="$sdk/platforms/android-35/android.jar"
target="${CARGO_TARGET_DIR:-$root/target}"
if [[ "$target" != /* ]]; then target="$root/$target"; fi
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/classes" "$stage/dex" "$(dirname "$output")"
android="$root/mobile/android"
sources=("$android/MobileStreams.java" "$android/ArchiveJob.java" "$android/DocumentStore.java"
  "$android/test/StreamProbe.java" "$android/test/PipeProvider.java" "$android/test/FixtureDocuments.java")
manifest="$android/test/AndroidManifest.xml"
if [[ -n "$coverage" ]]; then
  mkdir -p "$coverage"
  coverage="$(cd "$coverage" && pwd)"
  release="$stage/jacoco-0.8.14.zip"
  for artifact in cli agent; do
    if [[ "$artifact" == cli ]]; then
      digest=811c7f8c6b358c5d68a8973cfa867f6892be7a671b697a4b13c4b447e6daf75c
    else
      digest=3fb76eea65f81bd9415202bab34b6571728841dff1ab8e6bbe81adc2e299face
    fi
    jar="$coverage/$artifact.jar"
    candidate="$jar"
    if [[ ! -f "$jar" ]]; then
      if [[ ! -f "$release" ]]; then
        curl --fail --silent --show-error --location --retry 3 https://github.com/jacoco/jacoco/releases/download/v0.8.14/jacoco-0.8.14.zip -o "$release"
        printf '%s  %s\n' 0372447f54900b4e77bcb216985b7d31cf5318fc599f8f9346ee35830448c125 "$release" | shasum -a 256 -c -
      fi
      candidate="$stage/$artifact.jar"
      unzip -p "$release" "lib/jacoco$artifact.jar" > "$candidate"
    fi
    printf '%s  %s\n' "$digest" "$candidate" | shasum -a 256 -c -
    if [[ "$candidate" != "$jar" ]]; then
      mv "$candidate" "$jar"
    fi
  done
  sources+=("$android/MainActivity.java" "$android/test/CoverageActivity.java" "$android/test/CoverageProbe.java")
  javac --release 8 -cp "$platform:$coverage/agent.jar" -d "$stage/classes" "${sources[@]}"
  mkdir -p "$stage/bootstrap"
  mkdir "$coverage/classes"
  cp -R "$stage/classes/." "$coverage/classes/"
  javac --release 8 -cp "$platform:$stage/classes:$coverage/agent.jar" -d "$stage/bootstrap" "$android/test/CoverageInstrumentation.java"
  java -jar "$coverage/cli.jar" instrument "$stage/classes" --dest "$stage/instrumented"
  "$tools/d8" --min-api 26 --lib "$platform" --output "$stage/dex" \
    "$stage"/instrumented/dev/seven/prototype/*.class "$stage"/bootstrap/dev/seven/prototype/*.class "$coverage/agent.jar"
  manifest="$android/test/CoverageManifest.xml"
else
  javac --release 8 -cp "$platform" -d "$stage/classes" "${sources[@]}"
  "$tools/d8" --min-api 26 --lib "$platform" --output "$stage/dex" "$stage"/classes/dev/seven/prototype/*.class
fi
"$tools/aapt2" link --manifest "$manifest" -I "$platform" -o "$stage/raw.apk"
(cd "$stage/dex" && zip -0q ../raw.apk classes.dex)
mkdir -p "$stage/lib/$abi" "$stage/assets"
install -m 755 "$target/$rust_target/release/cratezip" "$stage/lib/$abi/libcratezip_cli.so"
install -m 644 "$android/privacy-policy.txt" "$stage/assets/privacy-policy.txt"
(cd "$stage" && zip -0qr raw.apk lib assets)
"$tools/zipalign" -P 16 -f 4 "$stage/raw.apk" "$stage/aligned.apk"
key="${CRATEZIP_TEST_KEYSTORE:-$stage/probe.p12}"
if [[ ! -f "$key" ]]; then
  keytool -genkeypair -alias stream-preview -keyalg RSA -keysize 2048 -validity 7 \
    -keystore "$key" -storetype PKCS12 -storepass preview-only -dname "CN=CrateZip local stream probe" >/dev/null 2>&1
fi
"$tools/apksigner" sign --ks "$key" --ks-pass pass:preview-only --out "$output" "$stage/aligned.apk"
"$tools/apksigner" verify "$output"
