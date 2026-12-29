# iOS local preview

Run `rustup target add aarch64-apple-ios-sim` from the repository root to add
the target to the repository's stable Rust toolchain. Run `bash mobile/ios/build-simulator.sh`
with Xcode and an installed iOS Simulator SDK. The resulting simulator app is
ad-hoc signed. Physical iPhone or iPad installation requires a development-signed
device build.

Use Files to select a source folder and then a numbered part, or select all
parts individually. Browse shows the archive listing. Extract and Compress
require a separate destination folder. Passwords for supported native
archive reads are optional.

The preview stages up to 256 MiB of input per operation. Extraction stages
up to 512 MiB and 4,096 filesystem items, with a maximum path depth of 64.
The preview coordinates reads and saves through the chosen Files provider.
Cancel before publication to discard the local result. Saving requires the
selected provider to support staging and moving the result within its folder.

Run `bash mobile/ios/test/run-picker-tests.sh SIMULATOR_UUID NEW_RESULTS_DIR`
with XcodeGen and a dedicated booted iPad Simulator. The tests use a synthetic
fixture in the preview's Files folder and keep the XCTest results in the
chosen results directory.
