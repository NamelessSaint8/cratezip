#!/usr/bin/env bash
set -euo pipefail
: "${BUNDLETOOL_JAR:?Set BUNDLETOOL_JAR to the bundletool release JAR}"
: "${CRATEZIP_PLAY_KEYSTORE:?Set CRATEZIP_PLAY_KEYSTORE to the upload keystore path}"
: "${CRATEZIP_PLAY_KEYSTORE_PASSWORD:?Set CRATEZIP_PLAY_KEYSTORE_PASSWORD from your credential store}"
version_code="${2:-1}"
if [[ ! "$version_code" =~ ^[1-9][0-9]{0,9}$ ]] || (( version_code > 2100000000 )); then
  echo "Provide a Play version code between 1 and 2100000000." >&2
  exit 2
fi
for tool_file in "$BUNDLETOOL_JAR" "$CRATEZIP_PLAY_KEYSTORE"; do
  if [[ "$tool_file" != /* || ! -r "$tool_file" ]]; then
    echo "Supply absolute, readable paths for bundletool and the upload keystore." >&2
    exit 2
  fi
done

android_api=36
source "$(dirname "$0")/compile-android.sh"
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml)
output="${1:-$root/dist/CrateZip-$version-Android-arm64.aab}"
if [[ "$output" != /* ]]; then output="$root/$output"; fi
mkdir -p "$(dirname "$output")" "$stage/res/drawable-nodpi" "$payload/manifest"
install -m 644 packaging/CrateZip.png "$stage/res/drawable-nodpi/cratezip.png"
"$tools/aapt2" compile --dir "$stage/res" -o "$stage/resources.zip"
"$tools/aapt2" link --proto-format --manifest mobile/android/PlayManifest.xml -I "$platform" \
  --version-name "$version" --version-code "$version_code" -R "$stage/resources.zip" -o "$stage/base.apk"
unzip -qo "$stage/base.apk" -d "$payload"
mv "$payload/AndroidManifest.xml" "$payload/manifest/"
(cd "$payload" && zip -qr "$stage/base.zip" .)
# Android must extract the archive engine before the app can execute it.
java -jar "$BUNDLETOOL_JAR" build-bundle --modules="$stage/base.zip" \
  --config=mobile/android/BundleConfig.json --output="$stage/unsigned.aab"
jarsigner -keystore "$CRATEZIP_PLAY_KEYSTORE" -storepass:env CRATEZIP_PLAY_KEYSTORE_PASSWORD \
  -signedjar "$stage/signed.aab" "$stage/unsigned.aab" "${CRATEZIP_PLAY_KEY_ALIAS:-cratezip-upload}"
jarsigner -verify "$stage/signed.aab"
java -jar "$BUNDLETOOL_JAR" validate --bundle="$stage/signed.aab"
mv "$stage/signed.aab" "$output"
printf 'Built %s\n' "$output"
