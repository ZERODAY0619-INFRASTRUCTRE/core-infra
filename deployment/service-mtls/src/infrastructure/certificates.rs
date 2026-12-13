//! A trust store contains only the exact, self-signed leaves for one direction.
use anyhow::Result;
use domains::{
    access::Plan,
    certificates::{Purpose, SERVER_NAME, VALIDITY_DAYS},
};
use openssl::{
    asn1::Asn1Time,
    bn::{BigNum, MsbOption},
    ec::{EcGroup, EcKey},
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    x509::{
        X509, X509Name,
        extension::{BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName},
    },
};
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};
use zeroize::Zeroizing;

fn private_write(path: &Path, data: &[u8]) -> Result<()> {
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
    leaf.set_not_after(Asn1Time::days_from_now(VALIDITY_DAYS)?.as_ref())?;
    leaf.append_extension(BasicConstraints::new().critical().build()?)?;
    leaf.append_extension(KeyUsage::new().critical().digital_signature().build()?)?;
    let mut purpose = ExtendedKeyUsage::new();
    if server {
        let san = SubjectAlternativeName::new()
            .dns(SERVER_NAME)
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

pub fn generate(dir: &Path, plan: &Plan) -> Result<()> {
    for node in plan.nodes.keys() {
        let folder = dir.join(node);
        fs::create_dir(&folder)?;
        fs::set_permissions(folder, fs::Permissions::from_mode(0o755))?;
    }
    for leaf in plan.links.iter().flat_map(|link| link.certificates()) {
        let owner = dir.join(leaf.owner);
        issue(&owner, &leaf.name, leaf.purpose == Purpose::Server)?;
        let certificate = format!("{}.crt", leaf.name);
        for peer in leaf.trusted_by {
            fs::copy(owner.join(&certificate), dir.join(peer).join(&certificate))?;
        }
    }
    // Only one namespace sees each subdirectory, mounted below the private host directory.
    for node in plan.nodes.keys() {
        for item in fs::read_dir(dir.join(node))? {
            fs::set_permissions(item?.path(), fs::Permissions::from_mode(0o444))?;
        }
    }
    Ok(())
}
