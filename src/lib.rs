//! CONSOLE Wallet — a simple native wallet built with Rune and anomaly-rune-ui.
//!
//! Run with `cargo run --release --bin consolewallet`.
//! The seed is stored at `~/.config/consolewallet/seed` (0600, override with CONSOLE_WALLET_FILE).

#![deny(unsafe_code)]

pub mod wallet;

use std::sync::mpsc::{self, Receiver, Sender};

use anomaly_rune_ui::{
    Button, ButtonTone, Callout, DensityProfile, Paint, SettingsRow, SettingsSection, Tone, page,
};
use rune::{App, AppSpec, Cx, El, ScrollSpec, TextEdit, Tx, Waker, col, text};
use rune_kit::TextInput;

use wallet::WalletSnapshot;

const DEFAULT_RPC: &str = "https://console.qzjvk.link";

enum Msg {
    Loaded(Result<WalletSnapshot, String>),
    Sent(Result<String, String>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    SetupPin,
    Locked,
    Unlocked,
}

struct WalletState {
    screen: Screen,
    pin: TextEdit,
    pin_confirm: TextEdit,
    active_pin: String,
    pending_legacy_seed: Option<String>,
    rpc: TextEdit,
    seed: TextEdit,
    address: TextEdit,
    to: TextEdit,
    amount: TextEdit,
    balance: String,
    status: String,
    error: bool,
    busy: bool,
    show_key: bool,
    wallet_path: String,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: Option<Waker>,
}

impl Default for WalletState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let path = wallet::default_wallet_path();
        let (screen, pending_legacy_seed, address, status, error) = match wallet::inspect_wallet_file(&path) {
            Ok(wallet::WalletFileKind::Missing) => {
                (Screen::SetupPin, None, String::new(), "Create a PIN to encrypt your new wallet".to_string(), false)
            }
            Ok(wallet::WalletFileKind::LegacySeed(seed)) => {
                (Screen::SetupPin, Some(seed), String::new(), "Existing wallet found — set a PIN to encrypt it".to_string(), false)
            }
            Ok(wallet::WalletFileKind::Encrypted { address }) => {
                (Screen::Locked, None, address, "Enter your PIN to unlock this wallet".to_string(), false)
            }
            Err(e) => (Screen::SetupPin, None, String::new(), format!("Wallet file error: {e}"), true),
        };
        let rpc = std::env::var("CONSOLE_RPC_URL")
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| DEFAULT_RPC.to_string());
        Self {
            screen,
            pin: TextEdit::new(""),
            pin_confirm: TextEdit::new(""),
            active_pin: String::new(),
            pending_legacy_seed,
            rpc: TextEdit::new(rpc),
            seed: TextEdit::new(""),
            address: TextEdit::new(address),
            to: TextEdit::new(""),
            amount: TextEdit::new("0.001"),
            balance: "Unlock the wallet to load your balance".to_string(),
            status,
            error,
            busy: false,
            show_key: false,
            wallet_path: path.clone(),
            tx,
            rx,
            waker: None,
        }
    }
}

impl WalletState {
    fn create_pin(&mut self) {
        let pin = self.pin.text.trim().to_string();
        let confirm = self.pin_confirm.text.trim().to_string();
        if let Err(e) = wallet::validate_pin(&pin) {
            self.error = true;
            self.status = e;
            return;
        }
        if pin != confirm {
            self.error = true;
            self.status = "PINs do not match".to_string();
            return;
        }
        let seed = self.pending_legacy_seed.clone().unwrap_or_else(wallet::generate_seed_hex);
        match wallet::save_encrypted_wallet(&self.wallet_path, &seed, &pin) {
            Ok(()) => {
                self.address = TextEdit::new(wallet::address_from_seed(&seed).unwrap_or_default());
                self.seed = TextEdit::new(seed);
                self.active_pin = pin;
                self.pending_legacy_seed = None;
                self.pin = TextEdit::new("");
                self.pin_confirm = TextEdit::new("");
                self.screen = Screen::Unlocked;
                self.error = false;
                self.status = format!("Wallet encrypted and unlocked ({})", self.wallet_path);
                self.refresh();
            }
            Err(e) => {
                self.error = true;
                self.status = e;
            }
        }
    }

    fn unlock(&mut self) {
        let pin = self.pin.text.trim().to_string();
        match wallet::load_encrypted_wallet(&self.wallet_path, &pin) {
            Ok(seed) => {
                self.address = TextEdit::new(wallet::address_from_seed(&seed).unwrap_or_default());
                self.seed = TextEdit::new(seed);
                self.active_pin = pin;
                self.pin = TextEdit::new("");
                self.screen = Screen::Unlocked;
                self.error = false;
                self.status = "Wallet unlocked".to_string();
                self.refresh();
            }
            Err(e) => {
                self.error = true;
                self.status = e;
            }
        }
    }

    fn lock(&mut self) {
        self.seed = TextEdit::new("");
        self.active_pin.clear();
        self.show_key = false;
        self.busy = false;
        self.error = false;
        self.balance = "Unlock the wallet to load your balance".to_string();
        self.pin = TextEdit::new("");
        self.screen = Screen::Locked;
        self.status = "Wallet locked — enter your PIN to unlock".to_string();
    }

    fn copy_address(&mut self, tx: &mut Tx) {
        let addr = self.address.text.trim().to_string();
        if addr.is_empty() {
            self.error = true;
            self.status = "No address available yet".to_string();
            return;
        }
        tx.copy(addr);
        self.error = false;
        self.status = "Address copied to clipboard".to_string();
    }

    fn import_seed(&mut self) {
        if self.screen != Screen::Unlocked || self.active_pin.is_empty() {
            self.error = true;
            self.status = "Unlock the wallet first".to_string();
            return;
        }
        let seed = self.seed.text.trim().to_string();
        match wallet::address_from_seed(&seed) {
            Ok(addr) => {
                match wallet::save_encrypted_wallet(&self.wallet_path, &seed, &self.active_pin) {
                    Ok(()) => {
                        self.error = false;
                        self.status = format!("Private key imported and encrypted in {}", self.wallet_path);
                    }
                    Err(e) => {
                        self.error = true;
                        self.status = format!("Key loaded, but save failed: {e}");
                        return;
                    }
                }
                self.address = TextEdit::new(addr);
                self.refresh();
            }
            Err(e) => {
                self.error = true;
                self.status = e;
            }
        }
    }

    fn toggle_key(&mut self) {
        self.show_key = !self.show_key;
    }

    fn generate(&mut self) {
        if self.screen != Screen::Unlocked || self.active_pin.is_empty() {
            self.error = true;
            self.status = "Unlock the wallet first".to_string();
            return;
        }
        let seed = wallet::generate_seed_hex();
        self.seed = TextEdit::new(seed);
        self.import_seed();
        if !self.error {
            self.status = format!("Generated a new wallet and encrypted it in {} — back up your seed!", self.wallet_path);
        }
    }

    fn refresh(&mut self) {
        if self.busy || self.screen != Screen::Unlocked {
            return;
        }
        let seed = self.seed.text.trim().to_string();
        if wallet::parse_seed(&seed).is_err() {
            self.error = true;
            self.status = "Enter or generate a valid 64-hex seed first".to_string();
            return;
        }
        let rpc = self.rpc.text.trim().to_string();
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.busy = true;
        self.error = false;
        self.status = "Contacting node…".to_string();
        std::thread::spawn(move || {
            let res = wallet::load_wallet(&rpc, &seed);
            let _ = tx.send(Msg::Loaded(res));
            if let Some(w) = waker {
                w();
            }
        });
    }

    fn send(&mut self) {
        if self.busy || self.screen != Screen::Unlocked {
            return;
        }
        let seed = self.seed.text.trim().to_string();
        if wallet::parse_seed(&seed).is_err() {
            self.error = true;
            self.status = "Enter or generate a valid 64-hex seed first".to_string();
            return;
        }
        let rpc = self.rpc.text.trim().to_string();
        let to = self.to.text.trim().to_string();
        let amount = self.amount.text.trim().to_string();
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.busy = true;
        self.error = false;
        self.status = "Signing and broadcasting transaction…".to_string();
        std::thread::spawn(move || {
            let res = wallet::send_console(&rpc, &seed, &to, &amount);
            let _ = tx.send(Msg::Sent(res));
            if let Some(w) = waker {
                w();
            }
        });
    }

    fn poll_messages(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.rx.try_recv() {
                Ok(Msg::Loaded(res)) => {
                    changed = true;
                    self.busy = false;
                    if self.screen != Screen::Unlocked { continue; }
                    match res {
                        Ok(snap) => {
                            self.address = TextEdit::new(snap.address);
                            self.balance = format!(
                                "{} CONSOLE · spendable {} · pending {} · height {} · supply {} · peers {}",
                                wallet::format_amount(snap.confirmed),
                                wallet::format_amount(snap.spendable),
                                wallet::format_amount(snap.pending),
                                snap.height,
                                wallet::format_amount(snap.total_supply),
                                snap.peers,
                            );
                            self.status = "Balance updated".to_string();
                            self.error = false;
                        }
                        Err(e) => {
                            self.error = true;
                            self.status = e;
                        }
                    }
                }
                Ok(Msg::Sent(res)) => {
                    changed = true;
                    self.busy = false;
                    if self.screen != Screen::Unlocked { continue; }
                    match res {
                        Ok(txid) => {
                            self.status = format!("Transaction accepted by node: {txid}");
                            self.error = false;
                            self.to = TextEdit::new("");
                            self.refresh();
                        }
                        Err(e) => {
                            self.error = true;
                            self.status = e;
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        changed
    }
}

fn setup(s: &mut WalletState, waker: Waker) {
    s.waker = Some(waker);
    if s.screen == Screen::Unlocked {
        s.refresh();
    }
}

fn poll(s: &mut WalletState, _now: f64, _tx: &mut Tx) -> bool {
    s.poll_messages()
}

fn wrap_view(p: Paint, body: El, top: f32, right: f32, bottom_pad: f32, left: f32,
             side: f32, touch: bool, max_w: f32) -> El {
    let content = col()
        .key("content")
        .w_full()
        .max_w(max_w)
        .self_center()
        .px(side)
        .pt(if touch { 14.0 } else { 18.0 })
        .pb(if touch { 24.0 } else { 28.0 })
        .child(body);
    let scroll = col()
        .key("scroll")
        .w_full()
        .grow(1.0)
        .shrink()
        .min_h(0.0)
        .pt(top)
        .pr(right)
        .pb(bottom_pad)
        .pl(left)
        .scroll(ScrollSpec { stick_bottom: false })
        .child(content);
    col()
        .key("window")
        .role("window")
        .w_full()
        .h_full()
        .fill(p.k.c.bg_deep)
        .child(scroll)
}

fn view(s: &WalletState, cx: &mut Cx<WalletState>) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let bottom_pad = bottom.max(cx.keyboard_inset());
    let touch = cx.touch_controls();
    let width = cx.window_size().0;
    let mut p = Paint::from_cx(cx, None, DensityProfile::Utility);
    if width < 560.0 || touch {
        p.layout.stacked_rows = true;
    }
    if width < 800.0 {
        p.layout.compact_nav = true;
    }
    let side = if touch || width < 560.0 { 16.0 } else { 22.0 };
    let hero = col()
        .key("hero")
        .gap(4.0)
        .child(text("CONSOLE Wallet").font(p.headline()).color(p.text()))
        .child(text("Native CONSOLE wallet · keys stay local").font(p.description()).color(p.muted()));

    if s.screen != Screen::Unlocked {
        let status = Callout::new(
            "status",
            if s.error { Tone::Danger } else { Tone::Accent },
            "Wallet status",
        )
        .description(s.status.clone())
        .build(p);
        let body = if s.screen == Screen::SetupPin {
            let pin = TextInput::new(&s.pin)
                .large()
                .label("New PIN (4-12 digits)")
                .placeholder("4-12 digits")
                .secure()
                .on_edit(|s: &mut WalletState| &mut s.pin)
                .build(p.k);
            let confirm = TextInput::new(&s.pin_confirm)
                .large()
                .label("Confirm PIN")
                .placeholder("Re-enter PIN")
                .secure()
                .on_edit(|s: &mut WalletState| &mut s.pin_confirm)
                .build(p.k);
            let create = Button::new("Create PIN & open wallet")
                .tone(ButtonTone::Primary)
                .key("create-pin")
                .on_press(|s: &mut WalletState| s.create_pin())
                .build(p);
            let desc = if s.pending_legacy_seed.is_some() {
                "Existing wallet found. Set a PIN to encrypt it and unlock the wallet."
            } else {
                "Set a PIN to encrypt a new wallet. The PIN is required every time you open the app."
            };
            let setup = SettingsSection::new("setup-pin", "Secure your wallet")
                .row(SettingsRow::new("pin", "PIN").description(desc).control(pin).build(p))
                .row(SettingsRow::new("confirm", "Confirm").description("Re-enter the same PIN").control(confirm).build(p))
                .row(SettingsRow::new("create-row", "Open wallet").description("Encrypt and unlock").control(create).build(p));
            page(p, "setup", [hero, setup.build(p), status])
        } else {
            let pin = TextInput::new(&s.pin)
                .large()
                .label("PIN")
                .placeholder("Enter PIN")
                .secure()
                .on_edit(|s: &mut WalletState| &mut s.pin)
                .build(p.k);
            let unlock = Button::new("Unlock")
                .tone(ButtonTone::Primary)
                .key("unlock")
                .on_press(|s: &mut WalletState| s.unlock())
                .build(p);
            let address = TextInput::new(&s.address)
                .label("Address")
                .read_only(true)
                .build(p.k);
            let copy_addr = Button::new("Copy address")
                .key("copy-address")
                .on_press(|s: &mut WalletState, tx: &mut Tx| s.copy_address(tx))
                .build(p);
            let locked = SettingsSection::new("unlock-wallet", "Unlock wallet")
                .row(SettingsRow::new("pin", "PIN").description("Enter the 4-12 digit PIN set on this device").control(pin).build(p))
                .row(SettingsRow::new("unlock-row", "Unlock").description("Decrypt key in memory for this session").control(unlock).build(p))
                .row(SettingsRow::new("address-row", "Address").description("Receive address").control(address).build(p))
                .row(SettingsRow::new("copy-row", "Copy").description("Copy your public receive address").control(copy_addr).build(p));
            page(p, "locked", [hero, locked.build(p), status])
        };
        let max_w = if width >= 1100.0 { 1040.0 } else { 720.0 };
        return wrap_view(p, body, top, right, bottom_pad, left, side, touch, max_w);
    }

    let rpc = TextInput::new(&s.rpc)
        .large()
        .label("Node RPC URL")
        .placeholder(DEFAULT_RPC)
        .on_edit(|s: &mut WalletState| &mut s.rpc)
        .build(p.k);
    let refresh = Button::new("Refresh balance")
        .tone(ButtonTone::Primary)
        .key("refresh")
        .disabled(s.busy)
        .on_press(|s: &mut WalletState| s.refresh())
        .build(p);
    let node = SettingsSection::new("node", "Node")
        .row(SettingsRow::new("rpc", "RPC URL").description("https://console.qzjvk.link or a local/custom node").control(rpc).build(p))
        .row(SettingsRow::new("refresh-row", "Sync").description("Load confirmed, spendable and pending balance").control(refresh).build(p));

    let seed_builder = TextInput::new(&s.seed)
        .large()
        .label(if s.show_key { "Private key (64 hex)" } else { "Private key (hidden)" })
        .placeholder("64 hex characters")
        .copy_button()
        .on_edit(|s: &mut WalletState| &mut s.seed);
    let seed = if s.show_key { seed_builder } else { seed_builder.secure() }.build(p.k);
    let reveal = Button::new(if s.show_key { "Hide key" } else { "Show key" })
        .key("reveal-key")
        .on_press(|s: &mut WalletState| s.toggle_key())
        .build(p);
    let generate = Button::new("Generate")
        .key("generate")
        .on_press(|s: &mut WalletState| s.generate())
        .build(p);
    let import = Button::new("Import")
        .key("import")
        .on_press(|s: &mut WalletState| s.import_seed())
        .build(p);
    let address = TextInput::new(&s.address)
        .label("Address")
        .read_only(true)
        .build(p.k);
    let copy_addr = Button::new("Copy address")
        .key("copy-address")
        .on_press(|s: &mut WalletState, tx: &mut Tx| s.copy_address(tx))
        .build(p);
    let lock = Button::new("Lock wallet")
        .key("lock-wallet")
        .on_press(|s: &mut WalletState| s.lock())
        .build(p);
    let balance_row = if s.busy {
        SettingsRow::new("balance", "Balance").status("Working…", Tone::Muted)
    } else if s.error {
        SettingsRow::new("balance", "Balance").status(s.balance.clone(), Tone::Danger)
    } else {
        SettingsRow::new("balance", "Balance").status(s.balance.clone(), Tone::Muted)
    };
    let summary = SettingsSection::new("summary", "Wallet")
        .row(balance_row.build(p))
        .row(SettingsRow::new("address", "Address").description("Share to receive CONSOLE, or use with consoleminer -u to mine").control(address).build(p))
        .row(SettingsRow::new("copy-row", "Copy").description("Copy your public receive address").control(copy_addr).build(p))
        .row(SettingsRow::new("lock-row", "Security").description("Lock the wallet; the encrypted key stays saved and is restored on unlock").control(lock).build(p));
    let wallet = SettingsSection::new("wallet", "Private key")
        .row(SettingsRow::new("seed", "Private key")
            .description("64-hex Ed25519 key — stored locally in app config. Keep it secret and back it up.")
            .control(seed).build(p))
        .row(SettingsRow::new("reveal-row", "Visibility")
            .description("Reveal or hide your private key on screen")
            .control(reveal).build(p))
        .row(SettingsRow::new("generate-row", "Generate")
            .description("Create a new wallet and save it locally")
            .control(generate).build(p))
        .row(SettingsRow::new("import-row", "Import")
            .description("Load a wallet from a 64-hex private key")
            .control(import).build(p));

    let to = TextInput::new(&s.to)
        .large()
        .label("Recipient")
        .placeholder("console1…")
        .on_edit(|s: &mut WalletState| &mut s.to)
        .build(p.k);
    let amount = TextInput::new(&s.amount)
        .label("Amount")
        .placeholder("CONSOLE amount, e.g. 1.5")
        .on_edit(|s: &mut WalletState| &mut s.amount)
        .build(p.k);
    let send = Button::new("Send CONSOLE")
        .tone(ButtonTone::Primary)
        .key("send")
        .disabled(s.busy)
        .on_press(|s: &mut WalletState| s.send())
        .build(p);
    let send_section = SettingsSection::new("send", "Send")
        .row(SettingsRow::new("to", "Recipient").control(to).build(p))
        .row(SettingsRow::new("amount-row", "Amount").description("Wallet balance is shown in CONSOLE").control(amount).build(p))
        .row(SettingsRow::new("send-row", "Broadcast").description("Sign locally and submit to the node; flat fee 0.001 CONSOLE").control(send).build(p));

    let status = Callout::new(
        "status",
        if s.error { Tone::Danger } else { Tone::Accent },
        if s.busy { "Working…" } else { "Wallet status" },
    )
    .description(s.status.clone())
    .build(p);

    let body = page(p, "wallet", [hero, summary.build(p), send_section.build(p), node.build(p), wallet.build(p), status]);

    let max_w = if width >= 1100.0 { 1040.0 } else { 720.0 };
    wrap_view(p, body, top, right, bottom_pad, left, side, touch, max_w)
}
fn spec() -> AppSpec<WalletState> {
    AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("CONSOLE Wallet", (860.0, 760.0), WalletState::default, view)
    }
}

/// Desktop entry point (normal Rune window with the standard close button).
pub fn run_desktop() {
    rune::run(spec());
}

/// Shared entry point used by Android (and available on desktop).
pub fn start() {
    App::new(spec()).run();
}

#[cfg(target_os = "android")]
rune::android_main!(start);

/// C entrypoint for SwiftUI / UIKit hosts linking the iOS static library.
#[cfg(target_os = "ios")]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub extern "C" fn consolewallet_create_view() -> *mut std::ffi::c_void {
    rune::ios::view_app(App::new(spec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_setup_encrypts_locks_and_unlocks() {
        let dir = std::env::temp_dir().join(format!("consolewallet-ui-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("seed");
        let seed = wallet::generate_seed_hex();
        let mut s = WalletState::default();
        s.wallet_path = path.display().to_string();
        s.screen = Screen::SetupPin;
        s.pending_legacy_seed = Some(seed.clone());
        s.pin = TextEdit::new("4829");
        s.pin_confirm = TextEdit::new("4829");
        s.busy = true; // skip background RPC during unit test
        s.create_pin();
        assert_eq!(s.screen, Screen::Unlocked);
        assert!(!s.error, "{}", s.status);
        assert_eq!(s.seed.text, seed);
        assert!(wallet::valid_address(&s.address.text));
        assert_eq!(wallet::load_encrypted_wallet(&path.display().to_string(), "4829").unwrap(), seed);
        s.lock();
        assert_eq!(s.screen, Screen::Locked);
        assert!(s.seed.text.is_empty());
        s.pin = TextEdit::new("4829");
        s.busy = true;
        s.unlock();
        assert_eq!(s.screen, Screen::Unlocked);
        assert_eq!(s.seed.text, seed);
        s.pin = TextEdit::new("0000");
        s.lock();
        s.pin = TextEdit::new("0000");
        s.busy = true;
        s.unlock();
        assert_eq!(s.screen, Screen::Locked);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn imported_key_persists_across_lock_and_unlock() {
        let dir = std::env::temp_dir().join(format!("consolewallet-ui-test3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("seed");
        let old_seed = wallet::generate_seed_hex();
        let new_seed = wallet::generate_seed_hex();
        let mut s = WalletState::default();
        s.wallet_path = path.display().to_string();
        s.screen = Screen::SetupPin;
        s.pending_legacy_seed = Some(old_seed.clone());
        s.pin = TextEdit::new("4829");
        s.pin_confirm = TextEdit::new("4829");
        s.busy = true;
        s.create_pin();
        assert_eq!(s.screen, Screen::Unlocked);
        assert_eq!(s.seed.text, old_seed);
        s.seed = TextEdit::new(new_seed.clone());
        s.import_seed();
        assert!(!s.error, "{}", s.status);
        assert_eq!(s.address.text, wallet::address_from_seed(&new_seed).unwrap());
        s.lock();
        assert_eq!(s.screen, Screen::Locked);
        assert!(s.seed.text.is_empty());
        s.pin = TextEdit::new("4829");
        s.busy = true;
        s.unlock();
        assert_eq!(s.screen, Screen::Unlocked);
        assert_eq!(s.seed.text, new_seed);
        assert_eq!(s.address.text, wallet::address_from_seed(&new_seed).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wrong_pin_or_mismatched_confirmation_stays_locked() {
        let dir = std::env::temp_dir().join(format!("consolewallet-ui-test2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = WalletState::default();
        s.wallet_path = dir.join("seed").display().to_string();
        s.screen = Screen::SetupPin;
        s.pending_legacy_seed = Some(wallet::generate_seed_hex());
        s.pin = TextEdit::new("1234");
        s.pin_confirm = TextEdit::new("9999");
        s.busy = true;
        s.create_pin();
        assert_eq!(s.screen, Screen::SetupPin);
        assert!(s.error);
        s.pin_confirm = TextEdit::new("1234");
        s.pin = TextEdit::new("12ab");
        s.create_pin();
        assert_eq!(s.screen, Screen::SetupPin);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_node_is_public_console_entrypoint() {
        let s = WalletState::default();
        assert_eq!(s.rpc.text, "https://console.qzjvk.link");
    }

    #[test]
    fn private_key_can_be_revealed_and_hidden() {
        let mut s = WalletState::default();
        assert!(!s.show_key);
        s.toggle_key();
        assert!(s.show_key);
        s.toggle_key();
        assert!(!s.show_key);
    }
}
