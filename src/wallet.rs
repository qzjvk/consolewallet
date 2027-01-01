//! CONSOLE wallet core: key derivation, address format, transaction building/signing and HTTP RPC.
//! No private key ever leaves this process.

use ed25519_dalek::{Signer, SigningKey};
use rand::rngs::OsRng;
use rand::RngCore;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use ring::pbkdf2;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::num::NonZeroU32;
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

pub const WALLET_FILE_VERSION: u32 = 2;
pub const KDF_ITERATIONS: u32 = 210_000;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct EncryptedWalletFile {
    version: u32,
    kdf: String,
    iterations: u32,
    salt: String,
    nonce: String,
    ciphertext: String,
    address: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalletFileKind {
    Missing,
    LegacySeed(String),
    Encrypted { address: String },
}

pub fn validate_pin(pin: &str) -> Result<(), String> {
    if pin.len() < 4 || pin.len() > 12 || !pin.chars().all(|c| c.is_ascii_digit()) {
        return Err("PIN must be 4-12 digits".to_string());
    }
    Ok(())
}

fn derive_pin_key(pin: &str, salt: &[u8], iterations: u32) -> Result<[u8; 32], String> {
    validate_pin(pin)?;
    if iterations < 10_000 {
        return Err("invalid KDF iterations".to_string());
    }
    let mut key = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(iterations).ok_or("invalid iterations")?,
        salt,
        pin.as_bytes(),
        &mut key,
    );
    Ok(key)
}

fn write_atomic_private(path: &str, content: &str) -> Result<(), String> {
    let p = std::path::Path::new(path);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create wallet dir: {e}"))?;
    }
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, content).map_err(|e| format!("cannot write {path}: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, p).map_err(|e| format!("cannot save {path}: {e}"))?;
    Ok(())
}

pub fn inspect_wallet_file(path: &str) -> Result<WalletFileKind, String> {
    let p = std::path::Path::new(path);
    if !p.exists() {
        return Ok(WalletFileKind::Missing);
    }
    let text = std::fs::read_to_string(p).map_err(|e| format!("cannot read {path}: {e}"))?;
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        let parsed: EncryptedWalletFile = serde_json::from_str(trimmed)
            .map_err(|_| "wallet file is corrupt or has an unsupported format".to_string())?;
        if parsed.version != WALLET_FILE_VERSION || parsed.kdf != "pbkdf2-hmac-sha256" {
            return Err("unsupported wallet file version".to_string());
        }
        Ok(WalletFileKind::Encrypted { address: parsed.address })
    } else {
        parse_seed(trimmed)?;
        Ok(WalletFileKind::LegacySeed(trimmed.to_string()))
    }
}

/// Encrypt a seed with a PIN-derived AES-256-GCM key and save atomically (0600).
pub fn save_encrypted_wallet(path: &str, seed_hex: &str, pin: &str) -> Result<(), String> {
    let seed = parse_seed(seed_hex)?;
    validate_pin(pin)?;
    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut salt);
    OsRng.fill_bytes(&mut nonce_bytes);
    let key_bytes = derive_pin_key(pin, &salt, KDF_ITERATIONS)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| "cannot initialize wallet encryption".to_string())?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let mut in_out = seed.to_vec();
    key.seal_in_place_append_tag(nonce, Aad::empty(), &mut in_out)
        .map_err(|_| "cannot encrypt wallet".to_string())?;
    let record = EncryptedWalletFile {
        version: WALLET_FILE_VERSION,
        kdf: "pbkdf2-hmac-sha256".to_string(),
        iterations: KDF_ITERATIONS,
        salt: hex::encode(salt),
        nonce: hex::encode(nonce_bytes),
        ciphertext: hex::encode(&in_out),
        address: address_from_seed(seed_hex)?,
    };
    let body = serde_json::to_string_pretty(&record).map_err(|e| format!("cannot encode wallet: {e}"))?;
    write_atomic_private(path, &(body + "\n"))
}

/// Decrypt an encrypted wallet file with the PIN; returns the 64-hex seed.
pub fn load_encrypted_wallet(path: &str, pin: &str) -> Result<String, String> {
    validate_pin(pin)?;
    let text = std::fs::read_to_string(path).map_err(|_| "wallet file not found".to_string())?;
    let parsed: EncryptedWalletFile = serde_json::from_str(text.trim())
        .map_err(|_| "wallet file is corrupt".to_string())?;
    if parsed.version != WALLET_FILE_VERSION || parsed.kdf != "pbkdf2-hmac-sha256" {
        return Err("unsupported wallet file version".to_string());
    }
    let salt = hex::decode(&parsed.salt).map_err(|_| "corrupt wallet salt".to_string())?;
    let nonce_raw = hex::decode(&parsed.nonce).map_err(|_| "corrupt wallet nonce".to_string())?;
    let mut data = hex::decode(&parsed.ciphertext).map_err(|_| "corrupt wallet ciphertext".to_string())?;
    if salt.len() != 16 || nonce_raw.len() != 12 {
        return Err("corrupt wallet encryption parameters".to_string());
    }
    let mut nonce_arr = [0u8; 12];
    nonce_arr.copy_from_slice(&nonce_raw);
    let key_bytes = derive_pin_key(pin, &salt, parsed.iterations)?;
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| "cannot initialize wallet decryption".to_string())?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_arr);
    let plain = key.open_in_place(nonce, Aad::empty(), &mut data)
        .map_err(|_| "wrong PIN or corrupted wallet".to_string())?;
    let seed_hex = hex::encode(plain);
    parse_seed(&seed_hex)?;
    if address_from_seed(&seed_hex)? != parsed.address {
        return Err("wallet address mismatch — file is corrupted".to_string());
    }
    Ok(seed_hex)
}

/// Legacy plain seed helpers (only used for migration/tests; never for new saves).
pub fn save_wallet_file(path: &str, seed_hex: &str) -> Result<(), String> {
    parse_seed(seed_hex)?;
    write_atomic_private(path, &format!("{}\n", seed_hex.trim()))
}

pub fn load_or_create_wallet_file(path: &str) -> Result<String, String> {
    match inspect_wallet_file(path)? {
        WalletFileKind::LegacySeed(s) => Ok(s),
        WalletFileKind::Missing => {
            let seed = generate_seed_hex();
            save_wallet_file(path, &seed)?;
            Ok(seed)
        }
        WalletFileKind::Encrypted { .. } => Err("wallet is PIN-encrypted".to_string()),
    }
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
    build_signed_tx_to(seed_hex, utxos, tip_height, to, amount, fee)
}

pub fn build_swap_funding_tx(seed_hex: &str, utxos: &[Utxo], tip_height: u64,
                             swap_addr: &str, amount: u64, fee: u64) -> Result<(Tx, u64), String> {
    if !valid_swap_address(swap_addr) {
        return Err("invalid swap address".to_string());
    }
    build_signed_tx_to(seed_hex, utxos, tip_height, swap_addr, amount, fee)
}

fn build_signed_tx_to(seed_hex: &str, utxos: &[Utxo], tip_height: u64,
                      to: &str, amount: u64, fee: u64) -> Result<(Tx, u64), String> {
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

pub const SWAP_MODE_2OF2: u8 = 1;
pub const SWAP_MODE_HTLC: u8 = 2;
pub const SWAP_ADDR_PREFIX: &str = "consoles1";
pub const SWAP_PAYLOAD_BYTES: usize = 138;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SwapSpec {
    pub mode: u8,
    pub lock_height: u64,
    pub claim1: String,
    pub claim2: String,
    pub refund: String,
    pub hash: String,
}

fn decode_pubkey_hex(field: &str) -> Result<[u8; 32], String> {
    if field.len() != 64 || !field.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid 32-byte hex key".to_string());
    }
    let raw = hex::decode(field).map_err(|_| "invalid hex key".to_string())?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn encoded_swap_payload(spec: &SwapSpec) -> Result<Vec<u8>, String> {
    if spec.mode != SWAP_MODE_2OF2 && spec.mode != SWAP_MODE_HTLC {
        return Err("invalid swap mode".to_string());
    }
    if spec.lock_height == 0 {
        return Err("swap lock height must be > 0".to_string());
    }
    let p1 = decode_pubkey_hex(&spec.claim1)?;
    let p2 = decode_pubkey_hex(&spec.claim2)?;
    let pr = decode_pubkey_hex(&spec.refund)?;
    let ph = decode_pubkey_hex(&spec.hash)?;
    let mut out = Vec::with_capacity(SWAP_PAYLOAD_BYTES);
    out.push(1u8);
    out.push(spec.mode);
    out.extend_from_slice(&spec.lock_height.to_le_bytes());
    out.extend_from_slice(&p1);
    out.extend_from_slice(&p2);
    out.extend_from_slice(&pr);
    out.extend_from_slice(&ph);
    Ok(out)
}

pub fn swap_address(spec: &SwapSpec) -> Result<String, String> {
    let payload = encoded_swap_payload(spec)?;
    let payload_hex = hex::encode(&payload);
    let ck = &sha256_hex(format!("CONSOLE-SWAP-ADDR-v1\n{payload_hex}").as_bytes())[0..8];
    Ok(format!("{SWAP_ADDR_PREFIX}{payload_hex}{ck}"))
}

pub fn swap_address_2of2(claim1: &str, claim2: &str, refund: &str, lock_height: u64) -> Result<String, String> {
    let spec = SwapSpec {
        mode: SWAP_MODE_2OF2,
        lock_height,
        claim1: claim1.to_lowercase(),
        claim2: claim2.to_lowercase(),
        refund: refund.to_lowercase(),
        hash: "0".repeat(64),
    };
    swap_address(&spec)
}

pub fn swap_address_htlc(claim: &str, refund: &str, preimage_hash_hex: &str, lock_height: u64) -> Result<String, String> {
    let spec = SwapSpec {
        mode: SWAP_MODE_HTLC,
        lock_height,
        claim1: claim.to_lowercase(),
        claim2: "0".repeat(64),
        refund: refund.to_lowercase(),
        hash: preimage_hash_hex.to_lowercase(),
    };
    swap_address(&spec)
}

pub fn parse_swap_address(addr: &str) -> Result<SwapSpec, String> {
    if !addr.starts_with(SWAP_ADDR_PREFIX) || addr.len() != 293 {
        return Err("not a swap address".to_string());
    }
    let body = &addr[SWAP_ADDR_PREFIX.len()..];
    let payload_hex = &body[..276];
    let ck = &body[276..];
    if !payload_hex.chars().all(|c| c.is_ascii_hexdigit()) || !ck.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("invalid swap address encoding".to_string());
    }
    let expected = &sha256_hex(format!("CONSOLE-SWAP-ADDR-v1\n{payload_hex}").as_bytes())[0..8];
    if !expected.eq_ignore_ascii_case(ck) {
        return Err("invalid swap address checksum".to_string());
    }
    let raw = hex::decode(payload_hex).map_err(|_| "invalid swap address hex".to_string())?;
    if raw.len() != SWAP_PAYLOAD_BYTES || raw[0] != 1 {
        return Err("unsupported swap address version".to_string());
    }
    let mode = raw[1];
    if mode != SWAP_MODE_2OF2 && mode != SWAP_MODE_HTLC {
        return Err("invalid swap mode".to_string());
    }
    let mut lh_bytes = [0u8; 8];
    lh_bytes.copy_from_slice(&raw[2..10]);
    let lock_height = u64::from_le_bytes(lh_bytes);
    if lock_height == 0 {
        return Err("invalid swap lock height".to_string());
    }
    Ok(SwapSpec {
        mode,
        lock_height,
        claim1: hex::encode(&raw[10..42]),
        claim2: hex::encode(&raw[42..74]),
        refund: hex::encode(&raw[74..106]),
        hash: hex::encode(&raw[106..138]),
    })
}

pub fn valid_swap_address(addr: &str) -> bool {
    parse_swap_address(addr).is_ok()
}

fn swap_spend_tx(prev_txid: &str, prev_index: u64, prev_amount: u64, witness: String,
                 to: &str, fee: u64) -> Result<(Tx, u64), String> {
    if !valid_address(to) { return Err("invalid recipient address".to_string()); }
    if fee < MIN_FEE { return Err(format!("fee must be at least {}", format_amount(MIN_FEE))); }
    if prev_amount <= fee { return Err("swap amount does not cover fee".to_string()); }
    let out_amount = prev_amount - fee;
    let tx = Tx {
        version: 1,
        inputs: vec![TxIn { prev_txid: prev_txid.to_string(), prev_index, signature: witness }],
        outputs: vec![TxOut { address: to.to_string(), amount: out_amount }],
        locktime: 0,
    };
    Ok((tx, out_amount))
}

fn swap_sighash_for(prev_txid: &str, prev_index: u64, to: &str, out_amount: u64) -> String {
    let unsigned = Tx {
        version: 1,
        inputs: vec![TxIn { prev_txid: prev_txid.to_string(), prev_index, signature: String::new() }],
        outputs: vec![TxOut { address: to.to_string(), amount: out_amount }],
        locktime: 0,
    };
    tx_sighash(&unsigned)
}

pub fn build_swap_claim_2of2(swap_addr: &str, prev_txid: &str, prev_index: u64, prev_amount: u64,
                             sig_seed1_hex: &str, sig_seed2_hex: &str,
                             to: &str, fee: u64) -> Result<(Tx, u64), String> {
    let spec = parse_swap_address(swap_addr)?;
    if spec.mode != SWAP_MODE_2OF2 { return Err("not a 2-of-2 swap address".to_string()); }
    let out_amount = prev_amount.checked_sub(fee).filter(|v| *v > 0).ok_or("swap amount does not cover fee")?;
    let sh = swap_sighash_for(prev_txid, prev_index, to, out_amount);
    let k1 = SigningKey::from_bytes(&parse_seed(sig_seed1_hex)?);
    let k2 = SigningKey::from_bytes(&parse_seed(sig_seed2_hex)?);
    let witness = format!("{}{}", hex::encode(k1.sign(sh.as_bytes()).to_bytes()), hex::encode(k2.sign(sh.as_bytes()).to_bytes()));
    swap_spend_tx(prev_txid, prev_index, prev_amount, witness, to, fee)
}

pub fn build_swap_refund(swap_addr: &str, prev_txid: &str, prev_index: u64, prev_amount: u64,
                         refund_seed_hex: &str, to: &str, fee: u64) -> Result<(Tx, u64), String> {
    let spec = parse_swap_address(swap_addr)?;
    let _ = spec;
    let out_amount = prev_amount.checked_sub(fee).filter(|v| *v > 0).ok_or("swap amount does not cover fee")?;
    let sh = swap_sighash_for(prev_txid, prev_index, to, out_amount);
    let key = SigningKey::from_bytes(&parse_seed(refund_seed_hex)?);
    let witness = hex::encode(key.sign(sh.as_bytes()).to_bytes());
    swap_spend_tx(prev_txid, prev_index, prev_amount, witness, to, fee)
}

pub fn build_swap_claim_htlc(swap_addr: &str, prev_txid: &str, prev_index: u64, prev_amount: u64,
                            claim_seed_hex: &str, preimage_hex: &str,
                            to: &str, fee: u64) -> Result<(Tx, u64), String> {
    let spec = parse_swap_address(swap_addr)?;
    if spec.mode != SWAP_MODE_HTLC { return Err("not an HTLC swap address".to_string()); }
    if preimage_hex.len() != 64 || !preimage_hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err("preimage must be 32 bytes hex".to_string());
    }
    let pre = hex::decode(preimage_hex).map_err(|_| "invalid preimage hex".to_string())?;
    if sha256_hex(&pre) != spec.hash {
        return Err("preimage does not match swap hashlock".to_string());
    }
    let out_amount = prev_amount.checked_sub(fee).filter(|v| *v > 0).ok_or("swap amount does not cover fee")?;
    let sh = swap_sighash_for(prev_txid, prev_index, to, out_amount);
    let key = SigningKey::from_bytes(&parse_seed(claim_seed_hex)?);
    let witness = format!("{}{}", hex::encode(key.sign(sh.as_bytes()).to_bytes()), preimage_hex.to_lowercase());
    swap_spend_tx(prev_txid, prev_index, prev_amount, witness, to, fee)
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
    fn encrypted_wallet_pin_roundtrip_and_wrong_pin() {
        let dir = std::env::temp_dir().join(format!("consolewallet-enc-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("seed");
        let path_s = path.display().to_string();
        let seed = hex::encode((11u8..=42u8).collect::<Vec<u8>>());
        save_encrypted_wallet(&path_s, &seed, "4829").unwrap();
        assert!(inspect_wallet_file(&path_s).unwrap() == WalletFileKind::Encrypted {
            address: address_from_seed(&seed).unwrap()
        });
        assert_eq!(load_encrypted_wallet(&path_s, "4829").unwrap(), seed);
        assert!(load_encrypted_wallet(&path_s, "0000").is_err());
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains(&seed));
        assert!(raw.contains("ciphertext"));
        assert!(validate_pin("123").is_err());
        assert!(validate_pin("abcd").is_err());
        assert!(validate_pin("1234").is_ok());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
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
    fn swap_address_roundtrip_and_htlc_claim_refund() {
        let s1 = hex::encode((1u8..=32u8).collect::<Vec<u8>>());
        let s2 = hex::encode((33u8..=64u8).collect::<Vec<u8>>());
        let sr = hex::encode((65u8..=96u8).collect::<Vec<u8>>());
        let pk1 = pubkey_hex_from_seed(&s1).unwrap();
        let pk2 = pubkey_hex_from_seed(&s2).unwrap();
        let pkr = pubkey_hex_from_seed(&sr).unwrap();
        let a1 = swap_address_2of2(&pk1, &pk2, &pkr, 1000).unwrap();
        let sp1 = parse_swap_address(&a1).unwrap();
        assert_eq!(sp1.mode, SWAP_MODE_2OF2);
        assert_eq!(sp1.lock_height, 1000);
        assert_eq!(sp1.claim1, pk1);
        assert_eq!(sp1.claim2, pk2);
        assert_eq!(sp1.refund, pkr);
        let a2 = swap_address_htlc(&pk1, &pkr, &"66".repeat(32), 2000).unwrap();
        let sp2 = parse_swap_address(&a2).unwrap();
        assert_eq!(sp2.mode, SWAP_MODE_HTLC);
        assert_eq!(sp2.lock_height, 2000);
        assert_eq!(sp2.hash, "66".repeat(32));
        assert!(valid_swap_address(&a1));
        assert!(!valid_address(&a1));

        let pre = "00".repeat(32);
        let hash = sha256_hex(&hex::decode(&pre).unwrap());
        let a3 = swap_address_htlc(&pk1, &pkr, &hash, 2000).unwrap();
        let (tx, _) = build_swap_claim_htlc(&a3, &"ab".repeat(32), 1, COIN, &s1, &pre,
                                            "console179b5562e8fe654f94078b112e8a98ba7901f853ae695bed7e0e3910bad04966484cf01d1", DEFAULT_FEE).unwrap();
        assert_eq!(tx.inputs[0].signature.len(), 192);
        assert!(tx.inputs[0].signature.ends_with(&pre));
        let (rtx, _) = build_swap_refund(&a3, &"ab".repeat(32), 1, COIN, &sr,
                                         "console179b5562e8fe654f94078b112e8a98ba7901f853ae695bed7e0e3910bad04966484cf01d1", DEFAULT_FEE).unwrap();
        assert_eq!(rtx.inputs[0].signature.len(), 128);

        let (ctx, _) = build_swap_claim_2of2(&a1, &"ab".repeat(32), 1, COIN, &s1, &s2,
                                             "console179b5562e8fe654f94078b112e8a98ba7901f853ae695bed7e0e3910bad04966484cf01d1", DEFAULT_FEE).unwrap();
        assert_eq!(ctx.inputs[0].signature.len(), 256);
    }

    #[test]
    fn swap_funding_tx_outputs_to_swap_address() {
        let s1 = hex::encode((1u8..=32u8).collect::<Vec<u8>>());
        let pk1 = pubkey_hex_from_seed(&s1).unwrap();
        let pk2 = pubkey_hex_from_seed(&hex::encode((33u8..=64u8).collect::<Vec<u8>>())).unwrap();
        let pkr = pubkey_hex_from_seed(&hex::encode((65u8..=96u8).collect::<Vec<u8>>())).unwrap();
        let send = address_from_seed(&s1).unwrap();
        let swap = swap_address_htlc(&pk1, &pkr, &sha256_hex(b"secret-preimage-32-bytes-long!!!"), 500).unwrap();
        let utxos = vec![Utxo { txid: sha256_hex(b"prev"), index: 0, address: send, amount: 2 * COIN, height: 1, coinbase: false }];
        let (tx, change) = build_swap_funding_tx(&s1, &utxos, 100, &swap, COIN, DEFAULT_FEE).unwrap();
        assert_eq!(tx.outputs[0].address, swap);
        assert_eq!(tx.outputs[0].amount, COIN);
        assert_eq!(change, COIN - DEFAULT_FEE);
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
