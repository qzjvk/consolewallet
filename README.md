# consolewallet

A simple native **CONSOLE** wallet built with [Rune](https://github.com/anomalyco/rune) and [anomaly-rune-ui](https://github.com/anomalyco/anomaly-rune-ui).

It stores an Ed25519 seed locally, derives a `console1…` address, shows confirmed/spendable/pending balance from a running [consolenode](https://github.com/qzjvk/consolenode), and builds/signs/submits transactions locally. Private keys never leave the app process; only signed transactions and public addresses are sent to the node.

## Features

- **Non-custodial keys**: 32-byte Ed25519 seed generated with the OS RNG, stored at `~/.config/consolewallet/seed` (0600; override with `CONSOLE_WALLET_FILE`). Import/generate in the UI.
- **`console1…` addresses**: Ed25519 public key + 8-hex SHA-256 checksum; validated locally and by the node.
- **Balance**: confirmed / spendable (coinbase outputs unlock after 10 blocks) / pending mempool balance, chain height, total supply, peer count.
- **Send CONSOLE**: choose recipient and amount, select spendable UTXOs, create change output, sign canonical tx body with Ed25519, submit to `/v1/tx`.
- **Mine to this wallet**: the address is directly usable with `consoleminer -o <node>:3333 -u <address>`; block rewards and fees land in this wallet and become spendable after maturity.
- **Native Rune + Anomaly UI**: `SettingsShell`, `SettingsSection`/`SettingsRow`, `TextInput`, `Button`, `Callout` with the Anomaly OpenCode theme.

## Build & run

Rune and anomaly-rune-ui are pinned to git revisions in `Cargo.toml`/`Cargo.lock`. Requires Rust (edition 2024) and the native build tools Rune needs on your platform (see the Rune README). Verified with Rust 1.101: `cargo test` (4 tests) and `cargo build --release`.

```sh
cargo build --release
./target/release/consolewallet
```

By default it talks to `http://127.0.0.1:18081` (change the **Node RPC URL** field for a remote node).

![CONSOLE Wallet](docs/wallet.png)

## Wallet file

- Path: `$CONSOLE_WALLET_FILE` if set, otherwise `~/.config/consolewallet/seed`.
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
src/main.rs      Rune application: state, background RPC threads, views
src/wallet.rs    keys, addresses, amounts, tx build/sign, HTTP RPC, wallet file
Cargo.toml       pinned Rune + anomaly-rune-ui revisions
Cargo.lock       locked dependency graph
docs/wallet.png  headless Rune render of the wallet
```

## Notes

- `http://` node URLs are supported directly; expose a node behind TLS/reverse proxy if you need remote access.
- The wallet does not store a transaction history; use the node's `/v1/tx/{txid}` after sending or query balances.
- This is an alpha UI kit; pin the same Rune revision as `Cargo.toml` when updating.
