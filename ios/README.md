# CONSOLE Wallet on iOS

The wallet crate is mobile-ready: `src/lib.rs` exports a SwiftUI/UIKit C entrypoint
(`consolewallet_create_view`, declared in `include/consolewallet.h`) and the crate builds as a
`staticlib` for iOS embedding as well as a standalone Rune app.

Native `.app` / `.ipa` compilation requires **macOS + Xcode + the iOS SDK** (Rune's
`scripts/ios-app` runs `cargo`, `xcodebuild`, `codesign`, and `xcrun`). It cannot be produced on
Linux.

On a Mac with the pinned Rune checkout and Rust installed:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
export RUNE_DIR=/path/to/anomalyco/rune
cd consolewallet

# Simulator build + .ipa
scripts/build-ios.sh --target sim --release --ipa

# Device build (requires signing identity + provisioning profile)
scripts/build-ios.sh --target device --release \
  --sign "Apple Development: Your Name (TEAMID)" \
  --provisioning-profile /path/to/profile.mobileprovision \
  --ipa
```

For embedding in an Xcode app instead, build the static library / XCFramework with Rune's
`scripts/ios-lib` and link `include/consolewallet.h`; call `consolewallet_create_view()` on the
main thread from a `RuneHostView` / `RuneViewController` host and wake it through
`rune_ios_view_wake`.
