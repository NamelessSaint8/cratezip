# Android local preview

Build with JDK, Rust's aarch64-linux-android target, Android platform 35, build
tools 36 and NDK 28.2 installed. Run `./mobile/android/build-preview.sh`.
The result is an ARM64 test APK signed with a one-use key; not a Play Store
build. Different preview signatures cannot upgrade each other.

The app uses Android's document picker to list and extract ZIP/7z archives or
pick files for ZIP compression. Select all numbered parts together. It stages
the chosen files locally, then exports through an explicitly chosen folder.
Allow room for the inputs and extracted results. Export to an arbitrary
document provider is not guaranteed atomic. Password entry, direct split
sibling discovery, post-quantum UI, and on-device acceptance remain open.
