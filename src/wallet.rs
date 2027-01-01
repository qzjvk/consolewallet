//! CONSOLE wallet core: key derivation, address format, transaction building/signing and HTTP RPC.
//! No private key ever leaves this process.

use ed25519_dalek::{Signer, SigningKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub const COIN: u64 = 100_000_000;
pub const MIN_FEE: u64 = 10_000;
pub const DEFAULT_FEE: u64 = 100_000; // 0.001 CONSOLE
pub const COINBASE_MATURITY: u64 = 10;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TxIn {
    pub prev_txid: String,
    pub prev_index: u64,
    pub signature: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TxOut {
    pub address: String,
    pub amount: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Tx {
    pub version: u64,
    pub inputs: Vec<TxIn>,
    pub outputs: Vec<TxOut>,
    pub locktime: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Utxo {
    pub txid: String,
    pub index: u64,
    pub address: String,
    pub amount: u64,
    pub height: u64,
    pub coinbase: bool,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Status {
    pub ok: bool,
    pub service: String,
    pub version: String,
    pub height: u64,
    pub tip_hash: String,
    pub genesis_hash: String,
    pub target: u64,
    pub total_supply: u64,
    pub mempool: u64,
    pub peers: u64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Balance {
    pub address: String,
    pub confirmed: u64,
    pub spendable: u64,
    pub pending: u64,
    pub height: u64,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct UtxoList {
    pub height: u64,
    pub utxos: Vec<Utxo>,
}

#[derive(Serialize, Deserialize, Debug)]
struct SubmitResult {
    ok: bool,
    txid: String,
}

#[derive(Serialize, Deserialize, Debug)]
struct ErrorBody {
    error: String,
}

pub struct WalletSnapshot {
    pub address: String,
    pub confirmed: u64,
    pub spendable: u64,
    pub pending: u64,
    pub height: u64,
    pub total_supply: u64,
    pub peers: u64,
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

pub fn default_wallet_path() -> String {
    match std::env::var("CONSOLE_WALLET_FILE") {
        Ok(p) if !p.trim().is_empty() => p,
        _ => {
            if let Some(dirs) = rune::dirs::AppDirs::new("consolewallet") {
                return dirs.config().join("seed").display().to_string();
            }
            let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
            format!("{home}/.config/consolewallet/seed")
        }
    }
}

/// Persist a seed atomically with owner-only permissions on Unix.
pub fn save_wallet_file(path: &str, seed_hex: &str) -> Result<(), String> {
    parse_seed(seed_hex)?;
    let p = std::path::Path::new(path);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create wallet dir: {e}"))?;
    }
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, format!("{}\n", seed_hex.trim())).map_err(|e| format!("cannot write {path}: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, p).map_err(|e| format!("cannot save {path}: {e}"))?;
    Ok(())
}

/// Load a 0600 seed file, or create a new wallet there on first launch.
pub fn load_or_create_wallet_file(path: &str) -> Result<String, String> {
    let p = std::path::Path::new(path);
    if p.exists() {
        let seed = std::fs::read_to_string(p).map_err(|e| format!("cannot read {path}: {e}"))?;
        let seed = seed.trim().to_string();
        parse_seed(&seed)?;
        return Ok(seed);
    }
    let seed = generate_seed_hex();
    save_wallet_file(path, &seed)?;
    Ok(seed)
}

pub fn generate_seed_hex() -> String {
    let key = SigningKey::generate(&mut OsRng);
    hex::encode(key.to_bytes())
}

pub fn parse_seed(seed_hex: &str) -> Result<[u8; 32], String> {
    let raw = hex::decode(seed_hex.trim()).map_err(|_| "seed must be hex".to_string())?;
    if raw.len() != 32 {
        return Err("seed must be 32 bytes (64 hex characters)".to_string());
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

pub fn pubkey_hex_from_seed(seed_hex: &str) -> Result<String, String> {
    let seed = parse_seed(seed_hex)?;
    let key = SigningKey::from_bytes(&seed);
    Ok(hex::encode(key.verifying_key().to_bytes()))
}

pub fn address_from_pubkey_hex(pk_hex: &str) -> Result<String, String> {
    let pk_hex = pk_hex.trim().to_lowercase();
    if pk_hex.len() != 64 || !pk_hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid public key".to_string());
    }
    let checksum = &sha256_hex(format!("CONSOLE-ADDR-v1\n{pk_hex}").as_bytes())[0..8];
    Ok(format!("console1{pk_hex}{checksum}"))
}

pub fn address_from_seed(seed_hex: &str) -> Result<String, String> {
    address_from_pubkey_hex(&pubkey_hex_from_seed(seed_hex)?)
}

pub fn valid_address(addr: &str) -> bool {
    if !addr.starts_with("console1") || addr.len() != 80 {
        return false;
    }
    let pk = &addr[8..72];
    let ck = &addr[72..80];
    if !pk.chars().all(|c| c.is_ascii_hexdigit()) || !ck.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    sha256_hex(format!("CONSOLE-ADDR-v1\n{pk}").as_bytes())[0..8] == *ck
}

pub fn parse_amount(text: &str) -> Result<u64, String> {
    let s = text.trim().replace(',', "");
    if s.is_empty() || s.starts_with('-') || s.starts_with('+') {
        return Err("invalid CONSOLE amount".to_string());
    }
    let (whole, frac) = match s.split_once('.') {
        Some((w, f)) => (w, f),
        None => (s.as_str(), ""),
    };
    if whole.is_empty() && frac.is_empty() {
        return Err("invalid CONSOLE amount".to_string());
    }
    if frac.len() > 8 || !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return Err("amount allows at most 8 decimal places".to_string());
    }
    let whole_v: u128 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| "amount too large".to_string())? };
    let mut frac_padded = frac.to_string();
    while frac_padded.len() < 8 {
        frac_padded.push('0');
    }
    let frac_v: u128 = if frac_padded.is_empty() { 0 } else { frac_padded.parse().map_err(|_| "invalid amount".to_string())? };
    let atomic = whole_v.checked_mul(COIN as u128).and_then(|v| v.checked_add(frac_v)).ok_or("amount too large")?;
    if atomic > u64::MAX as u128 {
        return Err("amount too large".to_string());
    }
    Ok(atomic as u64)
}

pub fn format_amount(atomic: u64) -> String {
    let whole = atomic / COIN;
    let frac = atomic % COIN;
    if frac == 0 {
        format!("{whole}")
    } else {
        let f = format!("{frac:08}");
        format!("{whole}.{}", f.trim_end_matches('0'))
    }
}

pub fn tx_body(tx: &Tx) -> String {
    let mut s = format!("CONSOLE-TX-v1\nversion={}\nlocktime={}\n", tx.version, tx.locktime);
    for i in &tx.inputs {
        s.push_str(&format!("in {}:{}\n", i.prev_txid, i.prev_index));
    }
    for o in &tx.outputs {
        s.push_str(&format!("out {}:{}\n", o.address, o.amount));
    }
    s
}

pub fn txid(tx: &Tx) -> String {
    sha256_hex(tx_body(tx).as_bytes())
}

pub fn tx_sighash(tx: &Tx) -> String {
    sha256_hex(format!("CONSOLE-TXSIG-v1\n{}", tx_body(tx)).as_bytes())
}

pub fn build_signed_tx(seed_hex: &str, utxos: &[Utxo], tip_height: u64,
                       to: &str, amount: u64, fee: u64) -> Result<(Tx, u64), String> {
    if !valid_address(to) {
        return Err("invalid recipient address".to_string());
    }
    if amount == 0 {
        return Err("amount must be greater than zero".to_string());
    }
    if fee < MIN_FEE {
        return Err(format!("fee must be at least {}", format_amount(MIN_FEE)));
    }
    let seed = parse_seed(seed_hex)?;
    let sender = address_from_seed(seed_hex)?;
    if to == sender {
        return Err("recipient is the same as the sender".to_string());
    }
    let spendable: Vec<&Utxo> = utxos.iter()
        .filter(|u| !u.coinbase || u.height + COINBASE_MATURITY <= tip_height + 1)
        .collect();
    let mut selected: Vec<&Utxo> = Vec::new();
    let mut total = 0u64;
    for u in spendable {
        selected.push(u);
        total = total.saturating_add(u.amount);
        if total >= amount.saturating_add(fee) {
            break;
        }
    }
    if total < amount.saturating_add(fee) {
        return Err(format!("insufficient spendable balance (have {}, need {})",
                           format_amount(total), format_amount(amount + fee)));
    }
    let change = total - amount - fee;
    let mut outputs = vec![TxOut { address: to.to_string(), amount }];
    if change > 0 {
        outputs.push(TxOut { address: sender, amount: change });
    }
    let inputs: Vec<TxIn> = selected.iter().map(|u| TxIn {
        prev_txid: u.txid.clone(), prev_index: u.index, signature: String::new(),
    }).collect();
    let mut tx = Tx { version: 1, inputs, outputs, locktime: 0 };
    let sighash = tx_sighash(&tx);
    let key = SigningKey::from_bytes(&seed);
    let sig = hex::encode(key.sign(sighash.as_bytes()).to_bytes());
    for input in &mut tx.inputs {
        input.signature = sig.clone();
    }
    Ok((tx, change))
}

fn http_request(base: &str, method: &str, path: &str, body: Option<&str>) -> Result<String, String> {
    let base = base.trim().trim_end_matches('/');
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err("node URL must start with http:// or https://".to_string());
    }
    let url = format!("{base}{path}");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(20))
        .timeout_write(Duration::from_secs(20))
        .build();
    let req = agent.request(method, &url).set("Content-Type", "application/json");
    let result = match body {
        Some(payload) => req.send_string(payload),
        None => req.call(),
    };
    match result {
        Ok(resp) => {
            let status = resp.status();
            let text = resp.into_string().map_err(|e| format!("response read failed: {e}"))?;
            if !(200..300).contains(&status) {
                let msg = serde_json::from_str::<ErrorBody>(&text).map(|e| e.error).unwrap_or_else(|_| text.trim().to_string());
                return Err(format!("node HTTP {status}: {msg}"));
            }
            Ok(text)
        }
        Err(ureq::Error::Status(status, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<ErrorBody>(&text).map(|e| e.error).unwrap_or_else(|_| text.trim().to_string());
            Err(format!("node HTTP {status}: {msg}"))
        }
        Err(ureq::Error::Transport(err)) => Err(format!("cannot reach node: {err}")),
    }
}

pub fn fetch_status(rpc: &str) -> Result<Status, String> {
    let text = http_request(rpc, "GET", "/v1/status", None)?;
    serde_json::from_str(&text).map_err(|e| format!("invalid status JSON: {e}"))
}

pub fn fetch_balance(rpc: &str, address: &str) -> Result<Balance, String> {
    if !valid_address(address) { return Err("invalid wallet address".to_string()); }
    let text = http_request(rpc, "GET", &format!("/v1/balance/{address}"), None)?;
    serde_json::from_str(&text).map_err(|e| format!("invalid balance JSON: {e}"))
}

pub fn fetch_utxos(rpc: &str, address: &str) -> Result<UtxoList, String> {
    if !valid_address(address) { return Err("invalid wallet address".to_string()); }
    let text = http_request(rpc, "GET", &format!("/v1/utxos/{address}"), None)?;
    serde_json::from_str(&text).map_err(|e| format!("invalid utxo JSON: {e}"))
}

pub fn submit_tx(rpc: &str, tx: &Tx) -> Result<String, String> {
    let body = serde_json::to_string(tx).map_err(|e| e.to_string())?;
    let text = http_request(rpc, "POST", "/v1/tx", Some(&body))?;
    let res: SubmitResult = serde_json::from_str(&text).map_err(|e| format!("invalid submit JSON: {e}"))?;
    if res.ok { Ok(res.txid) } else { Err("node rejected transaction".to_string()) }
}

pub fn load_wallet(rpc: &str, seed_hex: &str) -> Result<WalletSnapshot, String> {
    let address = address_from_seed(seed_hex)?;
    let status = fetch_status(rpc)?;
    let bal = fetch_balance(rpc, &address)?;
    Ok(WalletSnapshot {
        address,
        confirmed: bal.confirmed,
        spendable: bal.spendable,
        pending: bal.pending,
        height: bal.height,
        total_supply: status.total_supply,
        peers: status.peers,
    })
}

pub fn send_console(rpc: &str, seed_hex: &str, to: &str, amount_text: &str) -> Result<String, String> {
    let amount = parse_amount(amount_text)?;
    let address = address_from_seed(seed_hex)?;
    let status = fetch_status(rpc)?;
    let list = fetch_utxos(rpc, &address)?;
    let (tx, _change) = build_signed_tx(seed_hex, &list.utxos, status.height, to, amount, DEFAULT_FEE)?;
    let expected_id = txid(&tx);
    let submitted_id = submit_tx(rpc, &tx)?;
    if submitted_id != expected_id {
        return Err("node returned a different txid than the locally signed transaction".to_string());
    }
    Ok(submitted_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amount_roundtrip() {
        assert_eq!(parse_amount("1").unwrap(), COIN);
        assert_eq!(parse_amount("0.00000001").unwrap(), 1);
        assert_eq!(parse_amount("12.345").unwrap(), 1_234_500_000);
        assert!(parse_amount("1.123456789").is_err());
        assert_eq!(format_amount(1_234_500_000), "12.345");
    }

    #[test]
    fn wallet_file_roundtrip_and_overwrite() {
        let dir = std::env::temp_dir().join(format!("consolewallet-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("seed");
        let path_s = path.display().to_string();
        let seed = hex::encode((7u8..=38u8).collect::<Vec<u8>>());
        save_wallet_file(&path_s, &seed).unwrap();
        assert_eq!(load_or_create_wallet_file(&path_s).unwrap(), seed);
        let seed2 = hex::encode((9u8..=40u8).collect::<Vec<u8>>());
        save_wallet_file(&path_s, &seed2).unwrap();
        assert_eq!(load_or_create_wallet_file(&path_s).unwrap(), seed2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn address_from_known_seed() {
        let seed = hex::encode((1u8..=32u8).collect::<Vec<u8>>());
        let addr = address_from_seed(&seed).unwrap();
        assert_eq!(addr, "console179b5562e8fe654f94078b112e8a98ba7901f853ae695bed7e0e3910bad04966484cf01d1");
        assert!(valid_address(&addr));
    }

    #[test]
    fn build_tx_signs_and_adds_change() {
        use ed25519_dalek::{Signature, Verifier, VerifyingKey};
        let seed = hex::encode((1u8..=32u8).collect::<Vec<u8>>());
        let sender = address_from_seed(&seed).unwrap();
        let to_seed = hex::encode((33u8..=64u8).collect::<Vec<u8>>());
        let to = address_from_seed(&to_seed).unwrap();
        let utxos = vec![Utxo {
            txid: sha256_hex(b"prev"), index: 0, address: sender, amount: 2 * COIN,
            height: 1, coinbase: false,
        }];
        let (tx, change) = build_signed_tx(&seed, &utxos, 100, &to, COIN, DEFAULT_FEE).unwrap();
        assert_eq!(tx.outputs.len(), 2);
        assert_eq!(change, COIN - DEFAULT_FEE);
        assert_eq!(tx.outputs[0].address, to);
        assert_eq!(tx.outputs[0].amount, COIN);
        assert_eq!(tx.inputs[0].signature.len(), 128);
        let raw_pk = hex::decode(pubkey_hex_from_seed(&seed).unwrap()).unwrap();
        let mut pk = [0u8; 32];
        pk.copy_from_slice(&raw_pk);
        let vk = VerifyingKey::from_bytes(&pk).unwrap();
        let sig_bytes = hex::decode(&tx.inputs[0].signature).unwrap();
        let sig = Signature::from_slice(&sig_bytes).unwrap();
        let expected_tx = Tx { inputs: tx.inputs.iter().map(|i| TxIn { signature: String::new(), ..i.clone() }).collect(), ..tx.clone() };
        assert!(vk.verify(tx_sighash(&expected_tx).as_bytes(), &sig).is_ok());
        assert_eq!(txid(&expected_tx), txid(&tx));
    }
}

#[cfg(test)]
mod live_tests {
    #[test]
    #[ignore]
    fn public_node_status_over_https() {
        let st = super::fetch_status("https://console.qzjvk.link").expect("public https node");
        assert!(st.ok);
        assert!(st.height > 0);
        let bal = super::fetch_balance("https://console.qzjvk.link", "console171689018bbfd3b79f59aa3fa1bf93001aac126f7bfa43a3603aec612469ff06868c1e9aa").expect("balance");
        assert!(bal.confirmed > 0);
    }
}
