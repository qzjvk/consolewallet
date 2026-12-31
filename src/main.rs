//! CONSOLE Wallet — a simple native wallet built with Rune and anomaly-rune-ui.
//!
//! Run with `cargo run --release --bin consolewallet`.
//! The seed is stored at `~/.config/consolewallet/seed` (0600, override with CONSOLE_WALLET_FILE).

#![forbid(unsafe_code)]

mod wallet;

use std::sync::mpsc::{self, Receiver, Sender};

use anomaly_rune_ui::{
    Button, ButtonTone, Callout, DensityProfile, Paint, SettingsRow, SettingsSection, SettingsShell, Tone, page,
};
use rune::{AppSpec, Cx, El, TextEdit, Tx, Waker};
use rune_kit::TextInput;

use wallet::WalletSnapshot;

enum Msg {
    Loaded(Result<WalletSnapshot, String>),
    Sent(Result<String, String>),
}

struct WalletState {
    rpc: TextEdit,
    seed: TextEdit,
    address: TextEdit,
    to: TextEdit,
    amount: TextEdit,
    fee: TextEdit,
    balance: String,
    status: String,
    error: bool,
    busy: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    waker: Option<Waker>,
}

impl Default for WalletState {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        let path = wallet::default_wallet_path();
        let seed = match wallet::load_or_create_wallet_file(&path) {
            Ok(s) => s,
            Err(_) => wallet::generate_seed_hex(),
        };
        let address = wallet::address_from_seed(&seed).unwrap_or_default();
        Self {
            rpc: TextEdit::new("http://127.0.0.1:18081"),
            seed: TextEdit::new(seed),
            address: TextEdit::new(address),
            to: TextEdit::new(""),
            amount: TextEdit::new("0.001"),
            fee: TextEdit::new("0.001"),
            balance: "Press Refresh to load your balance".to_string(),
            status: format!("Wallet file: {path}"),
            error: false,
            busy: false,
            tx,
            rx,
            waker: None,
        }
    }
}

impl WalletState {
    fn import_seed(&mut self) {
        let seed = self.seed.text.trim().to_string();
        match wallet::address_from_seed(&seed) {
            Ok(addr) => {
                self.address = TextEdit::new(addr);
                self.error = false;
                self.status = "Seed loaded locally — no key left this app".to_string();
                self.refresh();
            }
            Err(e) => {
                self.error = true;
                self.status = e;
            }
        }
    }

    fn generate(&mut self) {
        let seed = wallet::generate_seed_hex();
        self.seed = TextEdit::new(seed);
        self.status = "Generated a new wallet — save your seed before closing!".to_string();
        self.import_seed();
    }

    fn refresh(&mut self) {
        if self.busy {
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
        if self.busy {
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
}

fn poll(s: &mut WalletState, _now: f64, _tx: &mut Tx) -> bool {
    s.poll_messages()
}

fn view(s: &WalletState, cx: &mut Cx<WalletState>) -> El {
    let p = Paint::from_cx(cx, None, DensityProfile::Utility);

    let rpc = TextInput::new(&s.rpc)
        .large()
        .label("Node RPC URL")
        .placeholder("http://127.0.0.1:18081")
        .on_edit(|s: &mut WalletState| &mut s.rpc)
        .build(p.k);
    let refresh = Button::new("Refresh balance")
        .tone(ButtonTone::Primary)
        .key("refresh")
        .on_press(|s: &mut WalletState| s.refresh())
        .build(p);
    let node = SettingsSection::new("node", "Node")
        .caption("CONSOLE JSON-RPC endpoint")
        .row(SettingsRow::new("rpc", "RPC URL").description("http://host:port of consolenode").control(rpc).build(p))
        .row(SettingsRow::new("refresh-row", "Sync").description("Load confirmed and pending balance").control(refresh).build(p));

    let seed = TextInput::new(&s.seed)
        .large()
        .secure()
        .label("Wallet seed")
        .placeholder("64 hex characters")
        .on_edit(|s: &mut WalletState| &mut s.seed)
        .build(p.k);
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
        .copy_button()
        .build(p.k);
    let balance_row = if s.busy {
        SettingsRow::new("balance", "Balance").status("Working…", Tone::Muted)
    } else if s.error {
        SettingsRow::new("balance", "Balance").status(s.balance.clone(), Tone::Danger)
    } else {
        SettingsRow::new("balance", "Balance").status(s.balance.clone(), Tone::Muted)
    };
    let wallet = SettingsSection::new("wallet", "Wallet")
        .caption("Keys are generated and signed locally; only the node sees signed transactions")
        .row(SettingsRow::new("seed", "Seed").description("Stored at ~/.config/consolewallet/seed (0600)").control(seed).control(generate).control(import).build(p))
        .row(SettingsRow::new("address", "Address").description("Share this address to receive CONSOLE, or pass it to consoleminer -u to mine").control(address).build(p))
        .row(balance_row.build(p));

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
        .caption("Minimum relay fee 0.0001 CONSOLE; this wallet uses a flat 0.001 CONSOLE fee")
        .row(SettingsRow::new("to", "Recipient").control(to).build(p))
        .row(SettingsRow::new("amount-row", "Amount").description("Wallet balance is shown in CONSOLE").control(amount).build(p))
        .row(SettingsRow::new("send-row", "Broadcast").description("Sign locally and submit to the node mempool").control(send).build(p));

    let status = Callout::new(
        "status",
        if s.error { Tone::Danger } else { Tone::Accent },
        if s.busy { "Working…" } else { "Wallet status" },
    )
    .description(s.status.clone())
    .build(p);

    let body = page(p, "wallet", [node.build(p), wallet.build(p), send_section.build(p), status]);
    SettingsShell::new("CONSOLE Wallet", body).build(p)
}

fn spec() -> AppSpec<WalletState> {
    AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new("CONSOLE Wallet", (860.0, 760.0), WalletState::default, view)
    }
}

fn main() {
    rune::run(spec());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_does_not_leave_seed_empty() {
        let s = WalletState::default();
        assert!(wallet::parse_seed(&s.seed.text).is_ok());
        assert!(wallet::valid_address(&s.address.text));
    }
}
