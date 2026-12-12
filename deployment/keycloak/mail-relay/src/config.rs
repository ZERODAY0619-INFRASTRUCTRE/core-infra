use anyhow::{Context, Result, ensure};
use openssl::{memcmp, sha::sha256};
use std::{
    env, fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
};
use zeroize::Zeroizing;

pub fn get(key: &str) -> Result<String> {
    let value = env::var(key).with_context(|| format!("missing {key}"))?;
    ensure!(
        !value.is_empty() && !value.chars().any(char::is_control),
        "invalid {key}"
    );
    Ok(value)
}
pub fn digest(value: &str) -> String {
    sha256(value.as_bytes())
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect()
}
pub fn same(left: &str, right: &str) -> bool {
    left.len() == right.len() && memcmp::eq(left.as_bytes(), right.as_bytes())
}
pub fn host(name: &str) -> bool {
    name.len() <= 253
        && name.contains('.')
        && name.parse::<Ipv4Addr>().is_err()
        && name.split('.').all(|p| {
            (1..=63).contains(&p.len())
                && !p.starts_with('-')
                && !p.ends_with('-')
                && p.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
}
pub fn mailbox(input: &str) -> bool {
    input.split_once('@').is_some_and(|(name, domain)| {
        (1..=64).contains(&name.len())
            && input.len() <= 254
            && host(domain)
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.+-".contains(&c))
    })
}
pub fn valid_issuer(value: &str) -> bool {
    value
        .strip_prefix("https://")
        .and_then(|v| v.split_once("/realms/"))
        .is_some_and(|(name, realm)| {
            host(name)
                && !realm.is_empty()
                && realm
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
        })
}
fn fingerprint(key: &str, len: usize) -> Result<String> {
    let v = get(key)?;
    ensure!(
        v.len() == len
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "invalid {key}"
    );
    Ok(v)
}
fn credential(key: &str) -> Result<Zeroizing<String>> {
    let value = Zeroizing::new(fs::read_to_string(get(key)?)?);
    let v = value.trim_end_matches(['\n', '\r']);
    ensure!(
        (30..=4096).contains(&v.len()) && v.bytes().all(|c| c.is_ascii_graphic()),
        "invalid credential"
    );
    Ok(Zeroizing::new(v.to_owned()))
}
pub fn address() -> Result<SocketAddrV4> {
    let address: SocketAddrV4 = get("RELAY_LISTEN")?.parse()?;
    ensure!(
        address.ip().is_private() && address.port() != 0,
        "private listener required"
    );
    Ok(address)
}
pub struct Settings {
    pub sender: String,
    pub issuer: String,
    pub username: String,
    pub password: Zeroizing<String>,
    pub account: String,
    pub api_token: Zeroizing<String>,
    pub recipient: String,
    pub subject: String,
    pub peer: Ipv4Addr,
    pub state: PathBuf,
    pub policy: PathBuf,
}
impl Settings {
    pub fn read() -> Result<Self> {
        let sender = get("RELAY_SENDER")?;
        let issuer = get("RELAY_ISSUER")?;
        let username = get("RELAY_SMTP_USERNAME")?;
        let peer: Ipv4Addr = get("RELAY_PEER")?.parse()?;
        ensure!(
            peer.is_private()
                && peer != *address()?.ip()
                && mailbox(&sender)
                && valid_issuer(&issuer)
                && username.bytes().all(|c| c.is_ascii_graphic()),
            "invalid mail identity"
        );
        Ok(Self {
            sender,
            issuer,
            username,
            peer,
            password: credential("RELAY_PASSWORD_FILE")?,
            api_token: credential("RELAY_API_TOKEN_FILE")?,
            account: fingerprint("RELAY_ACCOUNT_ID", 32)?,
            recipient: fingerprint("RELAY_RECIPIENT_SHA256", 64)?,
            subject: fingerprint("RELAY_SUBJECT_SHA256", 64)?,
            state: "/state".into(),
            policy: "/config/transactional".into(),
        })
    }
}
