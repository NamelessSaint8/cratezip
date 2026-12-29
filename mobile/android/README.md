# Android local preview

Build with JDK, Rust's `aarch64-linux-android` target, Android platform 35,
build tools 36 and NDK 28.2. Run `bash mobile/android/build-preview.sh`. The ARM64
APK is signed with a one-use local key. Switching between preview signing keys
requires a fresh install.

Browse or extract using individual files or a granted source folder. Select
all numbered parts when choosing individual files. In a granted folder,
select any numbered part to collect the exact same-stem set. Extract or
compress to ZIP by choosing a separate destination folder. Pick a subfolder
on removable storage because Android can restrict access to storage roots and
Downloads.

The preview imports up to 256 MiB per operation. Extraction stages up to
512 MiB and 4,096 filesystem items with a maximum path depth of 64. Cancel
before publication to discard the job. The destination provider must support
creating, renaming and deleting a staged result. Some providers may expose
temporary items during a save. Failed cleanup is reported in the app.

For the physical tablet, follow the microSD rules in the project AGENTS.md.
The probe in `test/` verifies unknown-length ContentProvider pipes, byte
limits, cancellation, and native archive creation and multipart extraction.
Build the preview before running `bash mobile/android/test/build-stream-probe.sh OUTPUT.apk`
so the probe can include the ARM64 archive executable.

## Android production coverage

The test-only coverage APK runs the real Android activity and native archive
engine. It intercepts the system file-picker result with a real test
DocumentsProvider and validates the requested intent. The UI workflows exercise
file selection, multipart folder browsing, compression, extraction, occupied-name
publication, privacy information and cancellation of a blocked document read.
The original production Java class files are instrumented using SHA-256-verified
JaCoCo 0.8.14, then used to produce actual LCOV with both covered and uncovered
executable lines. The result fails if any production Java class is missing or
has less than 90% line coverage. The small test instrumentation bootstrap is
compiled separately to configure JaCoCo before Android creates the runner.

Use JDK, the repository's stable Rust toolchain and the existing Android SDK/NDK
versions. Run against the physical tablet with its mounted portable volume UUID.

```sh
bash mobile/android/test/run-coverage.sh DEVICE_SERIAL PORTABLE_UUID /tmp/cratezip-android-coverage
```

The command verifies both microSD mounts, forces the APK to the adopted volume,
checks package and private-data paths, and saves fixtures and coverage data to
the requested portable volume. For an isolated test emulator, use `emulated`
in place of `PORTABLE_UUID`; this is accepted only when Android identifies the
device as an emulator. The test APK supports ARM64 and x86_64 native engines.
The production Android build remains ARM64. Coverage is emitted as `android.info`
in the fresh host work directory. Keep a test-only signing key outside the
checkout via `CRATEZIP_TEST_KEYSTORE` to repeat a physical install without
removing the existing coverage APK.

## Google Play bundle

The release target uses package `io.cratezip`, Android API 36, and ARM64. It uses a durable upload key for Play App Signing. The version name comes from `Cargo.toml`. Pass a larger version code for each later Play upload.

Install Android platform 36, build tools 36, NDK 28.2, the Rust `aarch64-linux-android` target, and [bundletool](https://developer.android.com/tools/bundletool). Set `BUNDLETOOL_JAR` and `CRATEZIP_PLAY_KEYSTORE` to their absolute paths. Export `CRATEZIP_PLAY_KEYSTORE_PASSWORD` from your local credential store. The key alias defaults to `cratezip-upload`.

```sh
bash mobile/android/build-play.sh CrateZip-Android.aab 1
```

The script signs and validates the AAB. Use Play App Signing for distribution to testers. Keep the private upload keystore outside the checkout. The asset `privacy-policy.txt` is shown inside the app and is the source for the public privacy-policy page linked in Play Console.
