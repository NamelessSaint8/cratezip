#!/usr/bin/env bash
set -euo pipefail
android_api=35
source "$(dirname "$0")/compile-android.sh"
output="${1:-$root/dist/CrateZip-Android-arm64-preview.apk}"
if [[ "$output" != /* ]]; then output="$root/$output"; fi
mkdir -p "$(dirname "$output")"
"$tools/aapt2" link --manifest mobile/android/AndroidManifest.xml -I "$platform" -o "$stage/raw.apk"
mv "$payload/dex/classes.dex" "$payload/classes.dex"
(cd "$payload" && zip -0qr "$stage/raw.apk" classes.dex lib assets)
"$tools/zipalign" -P 16 -f 4 "$stage/raw.apk" "$stage/aligned.apk"
# A one-use key for the experimental APK, never stored in the checkout.
keytool -genkeypair -alias cratezip-preview -keyalg RSA -keysize 2048 -validity 365 -keystore "$stage/preview.p12" -storetype PKCS12 -storepass preview-only -dname "CN=CrateZip local debug preview" >/dev/null 2>&1
"$tools/apksigner" sign --ks "$stage/preview.p12" --ks-pass pass:preview-only --out "$stage/signed.apk" "$stage/aligned.apk"
"$tools/apksigner" verify --verbose "$stage/signed.apk"
mv "$stage/signed.apk" "$output"
printf 'Built %s\n' "$output"
