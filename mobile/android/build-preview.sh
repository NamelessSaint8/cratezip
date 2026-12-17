#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$root"
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
tools="$sdk/build-tools/${ANDROID_BUILD_TOOLS_VERSION:-36.0.0}"
platform="$sdk/platforms/android-35/android.jar"
ndk="${ANDROID_NDK_HOME:-$sdk/ndk/28.2.13676358}"
case "$(uname -s)" in
  Darwin) toolchain="$ndk/toolchains/llvm/prebuilt/darwin-x86_64/bin" ;;
  Linux) toolchain="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin" ;;
  *) echo "Build the preview on macOS or Linux." >&2; exit 1 ;;
esac
output="${1:-$root/dist/CrateZip-Android-arm64-preview.apk}"
if [[ "$output" != /* ]]; then output="$root/$output"; fi
targetdir="${CARGO_TARGET_DIR:-$root/target}"
if [[ "$targetdir" != /* ]]; then targetdir="$root/$targetdir"; fi
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/classes" "$stage/dex" "$stage/lib/arm64-v8a" "$stage/assets/licenses" "$(dirname "$output")"
install -m 644 LICENSE LICENSE-MIT NOTICE "$stage/assets/licenses/"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$toolchain/aarch64-linux-android26-clang"
# Static liblzma and Zstandard use cc-rs, independently of Rust's linker.
export CC_aarch64_linux_android="$CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"
export AR_aarch64_linux_android="$toolchain/llvm-ar"
cargo build --locked --release --no-default-features --target aarch64-linux-android --bin cratezip
install -m 755 "$targetdir/aarch64-linux-android/release/cratezip" "$stage/lib/arm64-v8a/libcratezip_cli.so"
javac --release 8 -cp "$platform" -d "$stage/classes" mobile/android/MainActivity.java mobile/android/MobileStreams.java
"$tools/d8" --min-api 26 --lib "$platform" --output "$stage/dex" "$stage"/classes/dev/seven/prototype/*.class
"$tools/aapt2" link --manifest mobile/android/AndroidManifest.xml -I "$platform" -o "$stage/raw.apk"
cp "$stage/dex/classes.dex" "$stage/classes.dex"
(cd "$stage" && zip -0qr raw.apk classes.dex lib/arm64-v8a/libcratezip_cli.so assets)
"$tools/zipalign" -P 16 -f 4 "$stage/raw.apk" "$stage/aligned.apk"
# A one-use key for the experimental APK, never stored in the checkout.
keytool -genkeypair -alias cratezip-preview -keyalg RSA -keysize 2048 -validity 365 -keystore "$stage/preview.p12" -storetype PKCS12 -storepass preview-only -dname "CN=CrateZip local debug preview" >/dev/null 2>&1
"$tools/apksigner" sign --ks "$stage/preview.p12" --ks-pass pass:preview-only --out "$stage/signed.apk" "$stage/aligned.apk"
"$tools/apksigner" verify --verbose "$stage/signed.apk"
mv "$stage/signed.apk" "$output"
printf 'Built %s\n' "$output"
