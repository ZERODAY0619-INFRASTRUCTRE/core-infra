//! A single-recipient, implicit TLS submission endpoint for a private peer.
use crate::{
    config::{Settings, digest, mailbox, same},
    domains::{delivery, verification},
    infrastructure::tls,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufStream,
    },
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    time::timeout,
};
use zeroize::Zeroizing;

async fn line(reader: &mut (impl AsyncBufRead + Unpin), limit: usize) -> Result<Vec<u8>> {
    let mut bytes = vec![];
    timeout(
        Duration::from_secs(10),
        reader.take(limit as u64 + 1).read_until(b'\n', &mut bytes),
    )
    .await??;
    ensure!(
        bytes.len() <= limit && bytes.ends_with(b"\r\n"),
        "invalid SMTP line"
    );
    bytes.truncate(bytes.len() - 2);
    Ok(bytes)
}

async fn message(reader: &mut (impl AsyncBufRead + Unpin)) -> Result<Vec<u8>> {
    let mut wire = vec![];
    loop {
        let bytes = line(reader, 12000).await?;
        if bytes == b"." {
            return Ok(wire);
        }
        let data = bytes.strip_prefix(b".").unwrap_or(&bytes);
        ensure!(wire.len() + data.len() + 2 <= 65536, "oversize message");
        wire.extend(data);
        wire.extend(b"\r\n");
    }
}

fn authenticated(cfg: &Settings, encoded: &[u8]) -> bool {
    let Ok(bytes) = STANDARD.decode(encoded) else {
        return false;
    };
    let data = Zeroizing::new(bytes);
    let Ok(text) = std::str::from_utf8(&data) else {
        return false;
    };
    let parts: Vec<_> = text.split('\0').collect();
    matches!(parts.as_slice(),[id,user,pw] if (id.is_empty() || *id==cfg.username) && *user==cfg.username && same(pw,&cfg.password))
}
fn envelope<'a>(args: &'a str, field: &str) -> Option<&'a str> {
    let (prefix, address) = args.split_once(':')?;
    if !prefix.eq_ignore_ascii_case(field) {
        return None;
    }
    let (address, params) = address.trim_start().strip_prefix('<')?.split_once('>')?;
    if !params.is_empty()
        && !(params.starts_with(" SIZE=") && params[6..].parse::<u32>().is_ok_and(|n| n <= 65536))
    {
        return None;
    }
    Some(address)
}
async fn reply(stream: &mut (impl AsyncWrite + Unpin), text: &str) -> Result<()> {
    stream.write_all(text.as_bytes()).await?;
    stream.write_all(b"\r\n").await?;
    stream.flush().await?;
    Ok(())
}

pub async fn session(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    host: &str,
    cfg: &Settings,
) -> Result<()> {
    let mut io = BufStream::new(stream);
    reply(&mut io, &format!("220 {host} ESMTP")).await?;
    let mut greeted = false;
    let mut logged_in = false;
    let mut sender = false;
    let mut recipient = None;
    for _ in 0..64 {
        let request = Zeroizing::new(line(&mut io, 12000).await?);
        let input = std::str::from_utf8(&request)?;
        let (verb, args) = input.split_once(' ').unwrap_or((input, ""));
        let response = match verb.to_ascii_uppercase().as_str() {
            "QUIT" => return reply(&mut io, "221 Closing").await,
            "NOOP" => "250 OK",
            "RSET" => {
                sender = false;
                recipient = None;
                "250 OK"
            }
            "EHLO" if !args.is_empty() => {
                greeted = true;
                sender = false;
                recipient = None;
                reply(
                    &mut io,
                    &format!("250-{host}\r\n250-SIZE 65536\r\n250 AUTH PLAIN"),
                )
                .await?;
                continue;
            }
            "AUTH" if greeted && !logged_in => {
                let (mechanism, value) = args.split_once(' ').unwrap_or((args, ""));
                if !mechanism.eq_ignore_ascii_case("PLAIN") {
                    reply(&mut io, "504 Unsupported authentication").await?;
                    continue;
                }
                let proof = if value.is_empty() {
                    reply(&mut io, "334 ").await?;
                    Zeroizing::new(line(&mut io, 12000).await?)
                } else {
                    Zeroizing::new(value.as_bytes().to_vec())
                };
                if !authenticated(cfg, &proof) {
                    return reply(&mut io, "535 Authentication failed").await;
                }
                logged_in = true;
                "235 Authenticated"
            }
            _ if !logged_in => "530 Authentication required",
            "MAIL" => {
                sender = envelope(args, "FROM")
                    .is_some_and(|from| from.eq_ignore_ascii_case(&cfg.sender));
                recipient = None;
                if sender {
                    "250 Sender OK"
                } else {
                    "550 Sender rejected"
                }
            }
            "RCPT" if sender && recipient.is_none() => {
                let to = envelope(args, "TO").unwrap_or("").to_ascii_lowercase();
                if mailbox(&to) && same(&digest(&to), &cfg.recipient) {
                    recipient = Some(to);
                    "250 Recipient OK"
                } else {
                    "550 Recipient rejected"
                }
            }
            "DATA" if args.is_empty() && recipient.is_some() => {
                sender = false;
                let to = recipient.take().context("missing recipient")?;
                reply(&mut io, "354 End with CRLF.CRLF").await?;
                let wire = message(&mut io).await?;
                let Ok(token) = verification::extract(cfg, &wire, &to) else {
                    reply(&mut io, "550 Verification message required").await?;
                    continue;
                };
                match delivery::deliver(cfg, &to, &token).await {
                    Ok(()) => "250 Accepted",
                    Err(_) => "451 Delivery unavailable",
                }
            }
            _ => "503 Invalid sequence",
        };
        reply(&mut io, response).await?;
    }
    Ok(())
}

pub async fn serve(host: String, settings: Settings) -> Result<()> {
    let listen = crate::config::address()?;
    let listener = TcpListener::bind(listen).await?;
    let capacity = Arc::new(Semaphore::new(12));
    let settings = Arc::new(settings);
    loop {
        let (io, peer) = listener.accept().await?;
        if peer.ip() != settings.peer && peer.ip() != *listen.ip() {
            continue;
        }
        let Ok(permit) = capacity.clone().try_acquire_owned() else {
            continue;
        };
        let host = host.clone();
        let cfg = settings.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _ = timeout(Duration::from_secs(60), async {
                // Read each connection's pair from a single snapshot so renewal cannot mix keys.
                let pem = Zeroizing::new(std::fs::read("/cert/relay.pem")?);
                let mut tls =
                    timeout(Duration::from_secs(5), tls::accept(io, &host, &pem)).await??;
                if peer.ip() == *listen.ip() {
                    return reply(&mut tls, &format!("220 {host} ESMTP")).await;
                }
                session(tls, &host, &cfg).await
            })
            .await;
        });
    }
}

pub async fn health(host: &str) -> Result<()> {
    let stream = TcpStream::connect(crate::config::address()?).await?;
    let tls = tls::connect(stream, host, tls::trust()).await?;
    let greeting = line(&mut BufStream::new(tls), 512).await?;
    ensure!(
        greeting.starts_with(format!("220 {host} ").as_bytes()),
        "missing greeting"
    );
    Ok(())
}
