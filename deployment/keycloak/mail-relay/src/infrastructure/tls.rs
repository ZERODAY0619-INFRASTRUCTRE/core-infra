use anyhow::{Context, Result, ensure};
use openssl::ssl::{
    Ssl, SslConnector, SslContextBuilder, SslMethod, SslOptions, SslVerifyMode, SslVersion,
};
use openssl::{pkey::PKey, x509::X509};
use std::{path::Path, pin::Pin};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_openssl::SslStream;

fn policy(c: &mut SslContextBuilder) -> Result<()> {
    c.set_min_proto_version(Some(SslVersion::TLS1_3))?;
    c.set_max_proto_version(Some(SslVersion::TLS1_3))?;
    c.set_groups_list("X25519MLKEM768/P-521")?;
    c.set_options(SslOptions::CIPHER_SERVER_PREFERENCE | SslOptions::NO_TICKET);
    Ok(())
}
pub async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
    host: &str,
    pem: &[u8],
) -> Result<SslStream<S>> {
    let mut ctx = SslContextBuilder::new(SslMethod::tls_server())?;
    policy(&mut ctx)?;
    let mut chain = X509::stack_from_pem(pem)?.into_iter();
    let leaf = chain.next().context("missing leaf")?;
    ctx.set_certificate(&leaf)?;
    for cert in chain {
        ctx.add_extra_chain_cert(cert)?;
    }
    let key = PKey::private_key_from_pem(pem)?;
    ctx.set_private_key(&key)?;
    ctx.check_private_key()?;
    let mut stream = SslStream::new(Ssl::new(&ctx.build())?, io)?;
    Pin::new(&mut stream).accept().await?;
    ensure!(
        stream.ssl().servername(openssl::ssl::NameType::HOST_NAME) == Some(host),
        "SNI mismatch"
    );
    Ok(stream)
}
pub async fn connect<S: AsyncRead + AsyncWrite + Unpin>(
    io: S,
    host: &str,
    ca: &Path,
) -> Result<SslStream<S>> {
    let mut connector = SslConnector::builder(SslMethod::tls_client())?;
    policy(&mut connector)?;
    connector.set_ca_file(ca)?;
    connector.set_verify(SslVerifyMode::PEER);
    let ssl = connector.build().configure()?.into_ssl(host)?;
    let mut stream = SslStream::new(ssl, io)?;
    Pin::new(&mut stream).connect().await?;
    Ok(stream)
}
pub fn trust() -> &'static Path {
    Path::new("/etc/ssl/certs/ca-certificates.crt")
}
