# iOS prototype
Prerequisites: Xcode, installed iOS Simulator SDK, and Rust's aarch64-apple-ios-sim target. This is a simulator app, not an App Store package or device-signed build.
Integrate by copying bridge.rs to src/ios_bridge.rs, declaring it under cfg(target_os = "ios") in src/lib.rs, and adding [lib] crate-type = ["rlib", "staticlib"] to Cargo.toml. Then run bash mobile/ios/build-simulator.sh.
Use Files to select all numbered volumes together before choosing a writable destination folder; a security-scoped picker does not grant automatic access to unselected siblings. Imports are copied to scratch storage, so large archives need extra space. ZIP compression and standard ZIP/7z extraction are the prototype scope. No mobile drag-and-drop, native encrypted 7z, or post-quantum UI.
