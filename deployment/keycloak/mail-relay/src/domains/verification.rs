//! The relay constrains authenticated submissions. Only Keycloak verifies the HS512 signature.
use crate::config::{Settings, digest, same};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use mail_parser::{HeaderName, MessageParser, MimeHeaders, PartType};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Deserialize)]
struct Header {
    alg: String,
    kid: String,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Audience {
    One(String),
    Many(Vec<String>),
}
#[derive(Deserialize)]
struct Claims {
    iss: String,
    aud: Audience,
    sub: String,
    typ: String,
    eml: String,
    jti: String,
    nonce: String,
    exp: i64,
    iat: i64,
    #[serde(default)]
    nbf: i64,
    #[serde(default)]
    reduri: Option<String>,
    azp: Option<String>,
    asid: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    VerifyEmail,
    ResetPassword,
}

pub struct Action {
    pub kind: Kind,
    pub key: String,
}

pub fn validate(cfg: &Settings, token: &str, to: &str) -> Result<Kind> {
    ensure!(token.len() <= 12288, "oversize action");
    let mut parts = token.split('.');
    let header: Header = serde_json::from_slice(&B64.decode(parts.next().context("header")?)?)?;
    let claims: Claims = serde_json::from_slice(&B64.decode(parts.next().context("payload")?)?)?;
    ensure!(
        B64.decode(parts.next().context("signature")?)?.len() == 64
            && parts.next().is_none()
            && header.alg == "HS512"
            && !header.kid.is_empty(),
        "unexpected format"
    );
    let audience = match claims.aud {
        Audience::One(s) => s,
        Audience::Many(mut list) => {
            ensure!(list.len() == 1, "ambiguous audience");
            list.remove(0)
        }
    };
    let (kind, lifetime) = match claims.typ.as_str() {
        "verify-email" => (Kind::VerifyEmail, 43260),
        "reset-credentials" => {
            ensure!(
                claims.azp.is_some_and(|s| !s.is_empty())
                    && claims.asid.is_some_and(|s| !s.is_empty()),
                "unbound recovery action"
            );
            (Kind::ResetPassword, 300)
        }
        _ => anyhow::bail!("unsupported action"),
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
    ensure!(
        claims.iss == cfg.issuer
            && audience == cfg.issuer
            && !claims.nonce.is_empty()
            && !claims.jti.is_empty()
            && claims.reduri.as_deref().unwrap_or("").is_empty()
            && claims.eml.eq_ignore_ascii_case(to)
            && same(&digest(to), &cfg.recipient)
            && same(&digest(&claims.sub), &cfg.subject)
            && (now - 90..=now + 30).contains(&claims.iat)
            && claims.nbf <= now + 30
            && claims.exp > now
            && claims.exp > claims.iat
            && claims.exp <= claims.iat + lifetime,
        "action outside policy"
    );
    Ok(kind)
}

fn plain(text: &str, issuer: &str, keys: &mut BTreeSet<String>) -> Result<bool> {
    let prefix = format!("{issuer}/login-actions/action-token?");
    let mut recovery_fields = false;
    for word in text.split(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'')) {
        let Some(query) = word.strip_prefix(&prefix) else {
            continue;
        };
        ensure!(
            query.len() <= 24576 && !query.contains(['#', ';']),
            "unexpected URL"
        );
        let mut seen = BTreeSet::new();
        for (name, value) in form_urlencoded::parse(query.as_bytes()) {
            ensure!(
                seen.insert(name.to_string())
                    && !value.is_empty()
                    && value.len() <= 12288
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_.~-".contains(&b)),
                "invalid parameter"
            );
            match name.as_ref() {
                "key" => {
                    keys.insert(value.into_owned());
                }
                "client_id" | "tab_id" | "client_data" => {}
                "execution" | "auth_session_id" => recovery_fields = true,
                _ => anyhow::bail!("unexpected parameter"),
            }
        }
        ensure!(seen.contains("key"), "missing key");
    }
    Ok(recovery_fields)
}

pub fn extract(cfg: &Settings, wire: &[u8], to: &str) -> Result<Action> {
    ensure!(wire.len() <= 65536, "oversize message");
    let message = MessageParser::default()
        .parse(wire)
        .context("invalid MIME")?;
    ensure!(
        message.header_values(HeaderName::From).count() == 1
            && message.attachments.is_empty()
            && message.parts.len() <= 48,
        "ambiguous message"
    );
    let mut from = message.from().context("sender")?.iter();
    ensure!(
        from.next()
            .and_then(|a| a.address())
            .is_some_and(|address| address.eq_ignore_ascii_case(&cfg.sender))
            && from.next().is_none(),
        "wrong sender"
    );
    let mut keys = BTreeSet::new();
    let mut recovery_fields = false;
    let mut pending = vec![(0usize, 0)];
    while let Some((index, depth)) = pending.pop() {
        let part = message.parts.get(index).context("missing MIME part")?;
        ensure!(
            depth <= 4
                && !part.is_encoding_problem
                && !part
                    .content_disposition()
                    .is_some_and(|d| d.is_attachment()),
            "invalid MIME part"
        );
        match &part.body {
            PartType::Text(text) if part.is_content_type("text", "plain") => {
                recovery_fields |= plain(text, &cfg.issuer, &mut keys)?;
            }
            PartType::Html(_) => {}
            PartType::Multipart(children) if children.len() <= 12 => {
                pending.extend(children.iter().map(|id| (*id as usize, depth + 1)));
            }
            _ => anyhow::bail!("unsupported part"),
        }
    }
    ensure!(keys.len() == 1, "one action required");
    let key = keys.pop_first().context("missing token")?;
    let kind = validate(cfg, &key, to)?;
    ensure!(
        !recovery_fields || kind == Kind::ResetPassword,
        "unexpected recovery parameter"
    );
    Ok(Action { kind, key })
}
