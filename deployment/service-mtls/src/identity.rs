//! A trust store contains only the exact, self-signed leaves for one direction.
use anyhow::{Result, ensure};
use openssl::{
    asn1::Asn1Time,
    bn::{BigNum, MsbOption},
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    ssl::{
        SslContext, SslContextBuilder, SslMethod, SslOptions, SslSessionCacheMode, SslVerifyMode,
        SslVersion,
    },
    x509::{
        X509, X509Name,
        extension::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName},
        store::X509StoreBuilder,
    },
};
use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};
use zeroize::Zeroizing;

pub const SERVER: &str = "receiver.internal";

pub fn private_write(path: &Path, data: &[u8]) -> Result<()> {
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

pub fn issue(dir: &Path, name: &str, server: bool) -> Result<()> {
    let group = EcGroup::from_curve_name(Nid::SECP521R1)?;
    let key = PKey::from_ec_key(EcKey::generate(&group)?)?;
    let mut subject = X509Name::builder()?;
    subject.append_entry_by_text("CN", name)?;
    let subject = subject.build();
    let mut leaf = X509::builder()?;
    let mut serial = BigNum::new()?;
    serial.rand(150, MsbOption::ONE, false)?;
    leaf.set_serial_number(serial.to_asn1_integer()?.as_ref())?;
    leaf.set_version(2)?;
    leaf.set_issuer_name(&subject)?;
    leaf.set_subject_name(&subject)?;
    leaf.set_pubkey(&key)?;
    leaf.set_not_before(Asn1Time::days_from_now(0)?.as_ref())?;
    leaf.set_not_after(Asn1Time::days_from_now(397)?.as_ref())?;
    leaf.append_extension(BasicConstraints::new().critical().build()?)?;
    leaf.append_extension(KeyUsage::new().critical().digital_signature().build()?)?;
    let mut purpose = ExtendedKeyUsage::new();
    if server {
        let san = SubjectAlternativeName::new()
            .dns(SERVER)
            .build(&leaf.x509v3_context(None, None))?;
        leaf.append_extension(san)?;
        purpose.server_auth();
    } else {
        purpose.client_auth();
    }
    leaf.append_extension(purpose.build()?)?;
    leaf.sign(&key, MessageDigest::sha512())?;
    let private = Zeroizing::new(key.private_key_to_pem_pkcs8()?);
    private_write(&dir.join(format!("{name}.key")), &private)?;
    private_write(&dir.join(format!("{name}.crt")), &leaf.build().to_pem()?)?;
    Ok(())
}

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
    tls.set_groups_list("X25519MLKEM768:secp521r1")?;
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
