//! Configure OpenSSL with a per-route trust store and no shared session cache.
use anyhow::{Result, ensure};
use domains::certificates::KEY_EXCHANGE;
use openssl::{
    pkey::PKey,
    ssl::{
        SslContext, SslContextBuilder, SslMethod, SslOptions, SslSessionCacheMode, SslVerifyMode,
        SslVersion,
    },
    x509::{X509, store::X509StoreBuilder},
};
use std::{fs, path::Path};
use zeroize::Zeroizing;
pub fn context(dir: &Path, name: &str, peers: &[String], server: bool) -> Result<SslContext> {
    ensure!(
        !peers.is_empty() && (server || peers.len() == 1),
        "missing or ambiguous peer"
    );
    let mut tls = SslContextBuilder::new(if server {
        SslMethod::tls_server()
    } else {
        SslMethod::tls_client()
    })?;
    tls.set_min_proto_version(Some(SslVersion::TLS1_3))?;
    tls.set_max_proto_version(Some(SslVersion::TLS1_3))?;
    tls.set_groups_list(KEY_EXCHANGE)?;
    tls.set_options(SslOptions::NO_TICKET | SslOptions::CIPHER_SERVER_PREFERENCE);
    tls.set_session_cache_mode(SslSessionCacheMode::OFF);
    if server {
        tls.set_num_tickets(0)?;
    }
    tls.set_verify(SslVerifyMode::PEER | SslVerifyMode::FAIL_IF_NO_PEER_CERT);
    tls.set_verify_depth(0);
    let mut trust = X509StoreBuilder::new()?;
    for peer in peers {
        trust.add_cert(X509::from_pem(&fs::read(dir.join(format!("{peer}.crt")))?)?)?;
    }
    tls.set_cert_store(trust.build());
    let leaf = X509::from_pem(&fs::read(dir.join(format!("{name}.crt")))?)?;
    let private = Zeroizing::new(fs::read(dir.join(format!("{name}.key")))?);
    let key = PKey::private_key_from_pem(&private)?;
    tls.set_certificate(&leaf)?;
    tls.set_private_key(&key)?;
    tls.check_private_key()?;
    Ok(tls.build())
}
