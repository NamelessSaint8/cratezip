#!/usr/bin/env bash
set -euo pipefail
serial="${1:?Provide the Android device serial}"
fixture_volume="${2:?Provide the portable volume UUID or emulated for a test emulator}"
lab="${3:?Provide a fresh coverage work directory}"
root="$(cd "$(dirname "$0")/../../.." && pwd)"
cd "$root"
mkdir -p "$lab"
lab="$(cd "$lab" && pwd)"
package=dev.seven.coverageprobe
android() { adb -s "$serial" "$@"; }
emulator_window_state() {
  android shell dumpsys window policy | tr -d '\r' | grep -E '^[[:space:]]+(showing=|mIsShowing=|secure=|screenState=|interactiveState=)' || true
  android shell dumpsys window displays | tr -d '\r' | grep -E 'mCurrentFocus=|mFocusedApp=' || true
}
prepare_emulator_window() {
  echo "Emulator window before readiness:"
  emulator_window_state
  android shell input keyevent KEYCODE_WAKEUP
  android shell wm dismiss-keyguard
  local deadline=$((SECONDS + 10)) policy
  while :; do
    policy="$(android shell dumpsys window policy | tr -d '\r')"
    if grep -Eq '^[[:space:]]+showing=false$' <<< "$policy" &&
       grep -Eq '^[[:space:]]+mIsShowing=false$' <<< "$policy" &&
       grep -Eq '^[[:space:]]+screenState=SCREEN_STATE_ON$' <<< "$policy" &&
       grep -Eq '^[[:space:]]+interactiveState=INTERACTIVE_STATE_AWAKE$' <<< "$policy"; then
      echo "Emulator window ready:"
      emulator_window_state
      return
    fi
    if (( SECONDS >= deadline )); then
      echo "Emulator window is not awake and unlocked." >&2
      emulator_window_state
      return 1
    fi
    sleep 0.2
  done
}
abi="$(android shell getprop ro.product.cpu.abi | tr -d '\r')"
case "$abi" in
  arm64-v8a) rust_target=aarch64-linux-android ;;
  x86_64) rust_target=x86_64-linux-android ;;
  *) echo "Unsupported test architecture: $abi" >&2; exit 1 ;;
esac
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Library/Android/sdk}}"
ndk="${ANDROID_NDK_HOME:-$sdk/ndk/28.2.13676358}"
case "$(uname -s)" in
  Darwin) host=darwin-x86_64 ;;
  Linux) host=linux-x86_64 ;;
  *) echo "Build CrateZip for Android on macOS or Linux." >&2; exit 1 ;;
esac
toolchain="$ndk/toolchains/llvm/prebuilt/$host/bin"
export "CC_${rust_target//-/_}=$toolchain/${rust_target}26-clang"
export "AR_${rust_target//-/_}=$toolchain/llvm-ar"
linker="$(printf '%s' "$rust_target" | tr '[:lower:]-' '[:upper:]_')"
export "CARGO_TARGET_${linker}_LINKER=$toolchain/${rust_target}26-clang"
export CRATEZIP_TEST_ABI="$abi"
export CRATEZIP_TEST_KEYSTORE="${CRATEZIP_TEST_KEYSTORE:-$lab/probe.p12}"
cargo +1.99.1 build --locked --release --no-default-features --target "$rust_target" --bin cratezip
shasum -a 256 mobile/android/*.java mobile/android/test/*.java > "$lab/source.sha256"
bash mobile/android/test/build-stream-probe.sh "$lab/probe.apk" "$lab"
install_args=(-r --no-incremental)
if [[ "$fixture_volume" == emulated ]]; then
  [[ "$(android shell getprop ro.kernel.qemu | tr -d '\r')" == 1 ]] || { echo "Emulated fixture storage is supported only on test emulators." >&2; exit 1; }
else
  volumes="$(android shell sm list-volumes all | tr -d '\r')"
  printf '%s\n' "$volumes" > "$lab/volumes.txt"
  portable="$(awk -v uuid="$fixture_volume" '$1 ~ /^public:/ && $2 == "mounted" && $3 == uuid {print $3}' <<< "$volumes")"
  adopted="$(awk '$1 ~ /^private:/ && $2 == "mounted" && $3 != "null" {print $3}' <<< "$volumes")"
  [[ "$portable" == "$fixture_volume" && -n "$adopted" && "$adopted" != *$'\n'* ]] || { echo "Both requested portable and adopted microSD volumes must be mounted." >&2; exit 1; }
  install_args+=(--force-uuid "$adopted")
fi
android install "${install_args[@]}" "$lab/probe.apk"
android shell pm path "$package" | tee "$lab/package.txt"
android shell dumpsys package "$package" | grep -E 'volumeUuid=|dataDir=|codePath=' | tee "$lab/data-paths.txt"
if [[ "$fixture_volume" != emulated ]]; then
  grep -Fq "/mnt/expand/$adopted/" "$lab/package.txt"
  grep -Eq "dataDir=/mnt/expand/$adopted/" "$lab/data-paths.txt"
  grep -Fq "volumeUuid=$adopted" "$lab/data-paths.txt"
fi
if [[ "$fixture_volume" == emulated ]]; then
  prepare_emulator_window 2>&1 | tee "$lab/probe.log"
else
  : > "$lab/probe.log"
fi
android shell am instrument -w -r -e fixtureVolume "$fixture_volume" "$package/dev.seven.prototype.CoverageInstrumentation" | tee -a "$lab/probe.log"
if ! grep -Fxq 'INSTRUMENTATION_CODE: -1' <(tr -d '\r' < "$lab/probe.log"); then
  if [[ "$fixture_volume" == emulated ]]; then
    echo "Emulator window after failed instrumentation:" | tee -a "$lab/probe.log"
    emulator_window_state | tee -a "$lab/probe.log"
  fi
  exit 1
fi
capture="$(sed -n 's/^INSTRUMENTATION_RESULT: coverageFile=//p' "$lab/probe.log" | tr -d '\r')"
[[ -n "$capture" && "$capture" != *$'\n'* ]]
if [[ "$fixture_volume" != emulated ]]; then
  [[ "$capture" == /storage/"$fixture_volume"/Android/data/"$package"/files/*/coverage.exec ]]
  # User-owned external data is accessible through the test APK's own identity.
  if ! android push "$lab/probe.log" "$(dirname "$capture")/probe.log"; then
    android shell "run-as $package sh -c 'cat > \"$(dirname "$capture")/probe.log\"'" < "$lab/probe.log"
  fi
fi
# Instrumentation returns the same bytes written to the fixture volume, avoiding
# scoped-storage permissions on Android/data during host-side retrieval.
encoded="$(sed -n 's/^INSTRUMENTATION_RESULT: coverageData=//p' "$lab/probe.log" | tr -d '\r')"
[[ -n "$encoded" && "$encoded" != *$'\n'* ]]
printf '%s' "$encoded" | python3 -c 'import base64, sys; sys.stdout.buffer.write(base64.b64decode(sys.stdin.buffer.read(), validate=True))' > "$lab/coverage.exec"
test -s "$lab/coverage.exec"
shasum -a 256 -c "$lab/source.sha256"
java -jar "$lab/cli.jar" report "$lab/coverage.exec" --classfiles "$lab/classes" --xml "$lab/report.xml"
python3 mobile/android/test/jacoco-to-lcov.py "$lab/report.xml" > "$lab/android.info"
test -s "$lab/android.info"
