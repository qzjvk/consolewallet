# consolewallet

Simple CONSOLE desktop wallet written in Rust with Rune + anomaly-rune-ui.
Build: `cargo build --release` · Test: `cargo test` (core tx tests in `src/wallet.rs`).
Keep key material local: signing and tx construction happen in `src/wallet.rs`; only signed txs and public addresses go to consolenode.
