# consolewallet

Simple CONSOLE wallet for desktop, Android, and iOS written in Rust with Rune + anomaly-rune-ui.
Build: `cargo build --release` · Android: `scripts/build-android.sh` · iOS (macOS/Xcode): `scripts/build-ios.sh` · Test: `cargo test` (core tx tests in `src/wallet.rs`).
Keep key material local: signing and tx construction happen in `src/wallet.rs`; only signed txs and public addresses go to consolenode.
