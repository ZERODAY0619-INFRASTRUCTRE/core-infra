//! Reuse the registered account and replace the mail certificate only after chain validation.
use crate::{
    config::get,
    infrastructure::{acme, receipts::atomic, tls::trust},
};
use anyhow::{Context, Result, ensure};
use instant_acme::{
    AuthorizationStatus, ChallengeType, Identifier, NewOrder, OrderStatus, RetryPolicy,
};
use openssl::{
    asn1::Asn1Time,
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    stack::Stack,
    x509::{
        X509, X509Req, X509StoreContext, extension::SubjectAlternativeName, store::X509StoreBuilder,
    },
};
use std::{
    fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub fn valid_token(key: &str) -> bool {
    (16..=160).contains(&key.len())
        && key
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || b"_-".contains(&v))
}

pub(crate) fn bundle_ok(pem: &[u8], name: &str, ca: &Path) -> Result<bool> {
    let key = PKey::private_key_from_pem(pem)?;
    let mut chain = X509::stack_from_pem(pem)?.into_iter();
    let leaf = chain.next().context("missing leaf")?;
    ensure!(
        leaf.public_key()?.public_eq(&key)
            && leaf
                .subject_alt_names()
                .is_some_and(|names| names.iter().any(|san| san.dnsname() == Some(name))),
        "certificate mismatch"
    );
    let mut store = X509StoreBuilder::new()?;
    for cert in X509::stack_from_pem(&fs::read(ca)?)? {
        store.add_cert(cert)?;
    }
    let mut issuers = Stack::new()?;
    for cert in chain {
        issuers.push(cert)?;
    }
    ensure!(
        X509StoreContext::new()?.init(&store.build(), &leaf, &issuers, |ctx| ctx.verify_cert())?,
        "untrusted chain"
    );
    let next = Asn1Time::days_from_now(20)?;
    Ok(leaf.not_after() > next.as_ref())
}

struct Proof(PathBuf);
impl Drop for Proof {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub async fn renew(name: &str) -> Result<()> {
    let base = PathBuf::from(get("RELAY_ACME_DIR")?);
    let target = base.join("issued/relay.pem");
    if let Ok(pem) = fs::read(&target)
        && bundle_ok(&pem, name, trust()).unwrap_or(false)
    {
        return Ok(());
    }
    let account = acme::account().await?;
    let ids = [Identifier::Dns(name.to_owned())];
    let mut order = account.new_order(&NewOrder::new(&ids)).await?;
    let mut proofs = vec![];
    let mut authorizations = order.authorizations();
    while let Some(result) = authorizations.next().await {
        let mut auth = result?;
        ensure!(
            auth.identifier().to_string() == name,
            "unexpected ACME identifier"
        );
        if auth.status == AuthorizationStatus::Valid {
            continue;
        }
        ensure!(
            auth.status == AuthorizationStatus::Pending,
            "authorization unavailable"
        );
        let mut challenge = auth
            .challenge(ChallengeType::Http01)
            .context("HTTP validation unavailable")?;
        ensure!(valid_token(&challenge.token), "invalid token");
        let proof = base.join("challenges").join(&challenge.token);
        atomic(
            &proof,
            challenge.key_authorization().as_str().as_bytes(),
            0o644,
        )?;
        proofs.push(Proof(proof));
        challenge.set_ready().await?;
    }
    let retry = RetryPolicy::default();
    ensure!(
        order.poll_ready(&retry).await? == OrderStatus::Ready,
        "order not ready"
    );
    drop(proofs);
    let group = EcGroup::from_curve_name(Nid::SECP384R1)?;
    let key = PKey::from_ec_key(EcKey::generate(&group)?)?;
    let mut csr = X509Req::builder()?;
    csr.set_pubkey(&key)?;
    let mut extensions = Stack::new()?;
    extensions.push(
        SubjectAlternativeName::new()
            .dns(name)
            .build(&csr.x509v3_context(None))?,
    )?;
    csr.add_extensions(&extensions)?;
    csr.sign(&key, MessageDigest::sha384())?;
    order.finalize_csr(&csr.build().to_der()?).await?;
    let mut bundle = Zeroizing::new(order.poll_certificate(&retry).await?.into_bytes());
    bundle.push(b'\n');
    bundle.extend(key.private_key_to_pem_pkcs8()?);
    ensure!(
        bundle_ok(&bundle, name, trust())?,
        "certificate lifetime too short"
    );
    atomic(&target, &bundle, 0o640)
}
