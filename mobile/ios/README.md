# iOS local preview

Run `bash mobile/ios/build-simulator.sh` with Xcode, an installed iOS
Simulator SDK and Rust's `aarch64-apple-ios-sim` target. The resulting
Simulator app is ad-hoc signed. Physical iPhone or iPad installation requires
a development-signed device build.

In **Open archive**, use Files to choose an archive, select all numbered
parts individually, or choose a source folder and then a numbered part.
Browse the contents or choose a destination folder to extract the same selection.
On wider iPad layouts, the contents appear beside the archive controls.
**Create ZIP** also requires a destination folder. Passwords for supported
native archive reads are optional.

The preview stages up to 256 MiB of input per operation. Extraction stages
up to 512 MiB and 4,096 filesystem items, with a maximum path depth of 64.
The preview coordinates reads and saves through the chosen Files provider.
Cancel before publication to discard the local result. Saving requires the
selected provider to support staging and moving the result within its folder.

Run `bash mobile/ios/test/run-picker-tests.sh SIMULATOR_UUID NEW_RESULTS_DIR`
with XcodeGen and a dedicated booted iPad Simulator. The tests use a synthetic
fixture in the preview's Files folder and keep the XCTest results in the
chosen results directory.

For a device archive, run `bash mobile/ios/archive-store.sh PATH.xcarchive`
with XcodeGen, the iOS SDK and Rust's `aarch64-apple-ios` target. Set
`CRATEZIP_BUNDLE_ID`, `CRATEZIP_VERSION` and `CRATEZIP_BUILD` to the values
for the App Store Connect record. The archive is unsigned by default. Set
`CRATEZIP_APPLE_TEAM` to enable Xcode's automatic signing. Set
`CRATEZIP_ALLOW_PROVISIONING_UPDATES=1` when Xcode may update provisioning
in the signed-in developer account.
