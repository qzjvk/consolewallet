# consolewallet

A native **CONSOLE** wallet for desktop, Android, and iOS built with [Rune](https://github.com/anomalyco/rune) and [anomaly-rune-ui](https://github.com/anomalyco/anomaly-rune-ui).

It stores an Ed25519 seed locally, derives a `console1…` address, shows confirmed/spendable/pending balance from a running [consolenode](https://github.com/qzjvk/consolenode), and builds/signs/submits transactions locally. Private keys never leave the app process; only signed transactions and public addresses are sent to the node.

## Features

- **PIN-encrypted non-custodial keys**: 32-byte Ed25519 seed generated with the OS RNG, encrypted at rest with a user-defined 4–12 digit PIN using PBKDF2-HMAC-SHA256 (210,000 iterations) + AES-256-GCM. Stored in the platform app config directory via Rune `AppDirs` (`~/.config/consolewallet/seed` on Linux, app-private storage on Android/iOS; override with `CONSOLE_WALLET_FILE`, 0600). Existing plain seed files are migrated to the encrypted vault when you set a PIN. Lock/unlock support and automatic PIN gate on launch.
- **Reliable address copy** — explicit **Copy address** button (available when locked too) and private-key import that encrypts and saves immediately.
- **`console1…` addresses**: Ed25519 public key + 8-hex SHA-256 checksum; validated locally and by the node.
- **Balance**: confirmed / spendable (coinbase outputs unlock after 10 blocks) / pending mempool balance, chain height, total supply, peer count.
- **Send CONSOLE**: choose recipient and amount, select spendable UTXOs, create change output, sign canonical tx body with Ed25519, submit to `/v1/tx`.
- **Mine to this wallet**: the address is directly usable with `consoleminer -o wss://console.qzjvk.link -u <address>` (or browser mining at https://miner.qzjvk.link); block rewards and fees land in this wallet and become spendable after maturity.
- **Native Rune + Anomaly UI**: `SettingsSection`/`SettingsRow`, `TextInput`, `Button`, `Callout` with the Anomaly OpenCode theme, in a clean single-column window with no sidebar and the standard Rune desktop close button.
- **Mobile-ready**: responsive stacked rows, safe-area and soft-keyboard padding, touch-friendly layout, auto-refresh on launch, and Android/iOS Rune hosts.
- **Private key tools**: **Show key** reveals the 64-hex Ed25519 private key (seed), with copy support; **Generate** and **Import** replace it.
- **Swap transaction builders**: create `consoles1…` swap addresses (2-of-2 or HTLC), fund them, and build 2-of-2/HTLC claims and timelocked refunds via `src/wallet.rs` (shared with the node's swap consensus rules).
- **HTTPS by default**: talks to the public node at `https://console.qzjvk.link` using rustls, with `http://` still supported for local/custom nodes.

## Build & run

Rune and anomaly-rune-ui are pinned to git revisions in `Cargo.toml`/`Cargo.lock`. Requires Rust (edition 2024) and the native build tools Rune needs on your platform (see the Rune README). Verified with Rust 1.101: `cargo test` (6 tests), `cargo test -- --ignored` (live HTTPS RPC check), and `cargo build --release` (stripped/LTO release binary, ~28 MB). Headless snapshots need the optional tooling feature: `cargo build --release --features tooling`.

```sh
cargo build --release
./target/release/consolewallet
```

### Android APK

Requires Android SDK platform + build-tools + NDK, JDK `keytool`, `kotlinc`, Rust `aarch64-linux-android` target, and the pinned Rune checkout:

```sh
export ANDROID_HOME=$HOME/android-sdk
export JAVA_HOME=/usr/lib/jvm/java-25-openjdk-amd64
export PATH="$HOME/kotlin/bin:$JAVA_HOME/bin:$PATH"
scripts/build-android.sh
adb install -r target/android/arm64-v8a/consolewallet-arm64-v8a.apk
```

### iOS

Native iOS builds require macOS + Xcode + the iOS SDK (Rune's `scripts/ios-app`); Linux cannot produce an `.ipa`. The crate is ready for the Rune iOS host (staticlib + `consolewallet_create_view` C entrypoint in `include/consolewallet.h`); see `ios/README.md` and `scripts/build-ios.sh`.

By default it talks to the public CONSOLE node at `https://console.qzjvk.link` (override with `CONSOLE_RPC_URL` or edit the **Node RPC URL** field for a local/custom node such as `http://127.0.0.1:18081`).

![CONSOLE Wallet](docs/wallet.png)

## Wallet file

- Path: `$CONSOLE_WALLET_FILE` if set, otherwise Rune `AppDirs::new("consolewallet")` config dir + `/seed` (`~/.config/consolewallet/seed` on Linux).
- Format: 64 lowercase hex characters (32-byte Ed25519 seed), one line.
- The file is created with mode `0600` on Unix. **Back it up**; losing it loses the funds unless you saved the seed elsewhere.

## Transaction format (matches consolenode)

Address: `console1` + hex(ed25519 pubkey) + first 8 hex of `sha256("CONSOLE-ADDR-v1\n" + pubkey_hex)`.

Canonical transaction body:

```text
CONSOLE-TX-v1
version=1
locktime=0
in <prev_txid>:<prev_index>
out <address>:<amount_atomic>
```

`txid = sha256(body)`, `sighash = sha256("CONSOLE-TXSIG-v1\n" + body)`, signature = Ed25519 over the ASCII bytes of the hex sighash. Amounts are 8-decimal atomic units; default flat fee is `0.001 CONSOLE` (node minimum `0.0001`).

## Layout

```text
src/lib.rs       Rune application (desktop + Android/iOS entrypoints): state, RPC threads, views
src/main.rs      Desktop binary entrypoint
src/wallet.rs    keys, addresses, amounts, tx build/sign, HTTP RPC, wallet file
AndroidManifest.xml  Android Rune host manifest
scripts/         Android APK build + iOS build wrapper
include/         iOS C entrypoint header
Cargo.toml       pinned Rune + anomaly-rune-ui revisions
Cargo.lock       locked dependency graph
docs/wallet.png  headless Rune render of the wallet
```

## Notes

- Both `https://` and `http://` node URLs are supported. The public endpoint is `https://console.qzjvk.link`; a local node is `http://127.0.0.1:18081`.
- To appear on the Discord `.lb` leaderboard, run `.link <your console1... address>` in Discord; use `.unlink` to remove it.
- The wallet does not store a transaction history; use the node's `/v1/tx/{txid}` after sending or query balances.
- This is an alpha UI kit; pin the same Rune revision as `Cargo.toml` when updating.
