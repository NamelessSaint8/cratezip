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
