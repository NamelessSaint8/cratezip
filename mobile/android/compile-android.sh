#!/usr/bin/env bash
# Source from an Android packaging script after setting android_api.
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
tools="$sdk/build-tools/${ANDROID_BUILD_TOOLS_VERSION:-36.0.0}"
platform="$sdk/platforms/android-$android_api/android.jar"
ndk="${ANDROID_NDK_HOME:-$sdk/ndk/28.2.13676358}"
case "$(uname -s)" in
  Darwin) toolchain="$ndk/toolchains/llvm/prebuilt/darwin-x86_64/bin" ;;
  Linux) toolchain="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin" ;;
  *) echo "Build CrateZip for Android on macOS or Linux." >&2; exit 1 ;;
esac
targetdir="${CARGO_TARGET_DIR:-$root/target}"
if [[ "$targetdir" != /* ]]; then targetdir="$root/$targetdir"; fi
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
payload="$stage/payload"
mkdir -p "$stage/classes" "$payload/dex" "$payload/lib/arm64-v8a" "$payload/assets/licenses"
install -m 644 LICENSE LICENSE-MIT NOTICE "$payload/assets/licenses/"
install -m 644 mobile/android/privacy-policy.txt "$payload/assets/"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$toolchain/aarch64-linux-android26-clang"
# Static liblzma and Zstandard use cc-rs, independently of Rust's linker.
export CC_aarch64_linux_android="$CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER"
export AR_aarch64_linux_android="$toolchain/llvm-ar"
cargo build --locked --release --no-default-features --target aarch64-linux-android --bin cratezip
install -m 755 "$targetdir/aarch64-linux-android/release/cratezip" "$payload/lib/arm64-v8a/libcratezip_cli.so"
javac --release 8 -cp "$platform" -d "$stage/classes" mobile/android/MainActivity.java mobile/android/ArchiveJob.java mobile/android/DocumentStore.java mobile/android/MobileStreams.java
"$tools/d8" --min-api 26 --lib "$platform" --output "$payload/dex" "$stage"/classes/dev/seven/prototype/*.class
