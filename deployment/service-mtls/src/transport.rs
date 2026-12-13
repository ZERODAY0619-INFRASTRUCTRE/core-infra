//! Each listener has one destination. Peers cannot request another address.
use crate::identity;
#[cfg(test)]
#[path = "handshake_tests.rs"]
mod handshake_tests;
use anyhow::{Result, bail, ensure};
use openssl::ssl::{Ssl, SslContext};
use serde::{Deserialize, Serialize};
use std::{net::SocketAddrV4, path::Path, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, TcpStream},
    sync::Semaphore,
    task::JoinSet,
    time::timeout,
};
use tokio_openssl::SslStream;

#[derive(Deserialize, Serialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub listen: SocketAddrV4,
    pub destination: SocketAddrV4,
    pub server: bool,
    pub identity: String,
    pub trust: Vec<String>,
}

impl Endpoint {
    fn context(&self, dir: &Path) -> Result<SslContext> {
        ensure!(
            self.listen.ip().is_loopback() != self.server,
            "invalid listener scope"
        );
        ensure!(
            !self.destination.ip().is_unspecified()
                && self.listen.port() != 0
                && self.destination.port() != 0,
            "invalid destination"
        );
        identity::context(dir, &self.identity, &self.trust, self.server)
    }
}

const CHECK: u8 = 1;
const OPEN: u8 = 2;
const READY: u8 = 3;
const DEADLINE: Duration = Duration::from_secs(8);

async fn dial(addr: SocketAddrV4, ctx: &SslContext, action: u8) -> Result<SslStream<TcpStream>> {
    let mut ssl = Ssl::new(ctx)?;
    ssl.set_hostname(identity::SERVER)?;
    ssl.param_mut().set_host(identity::SERVER)?;
    let tcp = TcpStream::connect(addr).await?;
    tcp.set_nodelay(true)?;
    let mut tls = SslStream::new(ssl, tcp)?;
    Pin::new(&mut tls).connect().await?;
    tls.write_u8(action).await?;
    // TLS 1.3 clients need a server response to confirm that their certificate was accepted.
    ensure!(tls.read_u8().await? == READY, "peer refused the connection");
    Ok(tls)
}

async fn connect(
    route: &Endpoint,
    ctx: &SslContext,
    stream: TcpStream,
) -> Result<Option<(TcpStream, SslStream<TcpStream>)>> {
    stream.set_nodelay(true)?;
    if !route.server {
        return Ok(Some((stream, dial(route.destination, ctx, OPEN).await?)));
    }
    let mut tls = SslStream::new(Ssl::new(ctx)?, stream)?;
    Pin::new(&mut tls).accept().await?;
    match tls.read_u8().await? {
        CHECK => {
            tls.write_u8(READY).await?;
            tls.shutdown().await?;
            Ok(None)
        }
        OPEN => {
            let local = TcpStream::connect(route.destination).await?;
            local.set_nodelay(true)?;
            tls.write_u8(READY).await?;
            Ok(Some((local, tls)))
        }
        _ => bail!("unknown connection type"),
    }
}

// The probe runs in the proxy container and must observe sockets owned by PID 1.
fn listeners(routes: &[Endpoint]) -> Result<()> {
    let mut sockets = std::collections::BTreeSet::new();
    for entry in std::fs::read_dir("/proc/1/fd")? {
        let Ok(link) = std::fs::read_link(entry?.path()) else {
            continue;
        };
        let raw = link.to_string_lossy();
        if let Some(id) = raw
            .strip_prefix("socket:[")
            .and_then(|s| s.strip_suffix(']'))
        {
            sockets.insert(id.to_owned());
        }
    }
    let table = std::fs::read_to_string("/proc/net/tcp")?;
    for r in routes {
        let addr = format!(
            "{:08X}:{:04X}",
            u32::from_ne_bytes(r.listen.ip().octets()),
            r.listen.port()
        );
        ensure!(
            table.lines().any(|line| {
                let row: Vec<_> = line.split_ascii_whitespace().collect();
                row.len() >= 10 && row[1] == addr && row[3] == "0A" && sockets.contains(row[9])
            }),
            "missing listener"
        );
    }
    Ok(())
}
pub async fn run(dir: &Path, probe: bool) -> Result<()> {
    let routes: Vec<Endpoint> = serde_json::from_slice(&std::fs::read(dir.join("routes.json"))?)?;
    ensure!(!routes.is_empty(), "no listeners configured");
    if probe {
        listeners(&routes)?;
    }
    let mut tasks = JoinSet::new();
    for route in routes {
        let context = route.context(dir)?;
        if probe {
            if !route.server {
                timeout(DEADLINE, dial(route.destination, &context, CHECK)).await??;
            }
            continue;
        }
        let listener = TcpListener::bind(route.listen).await?;
        let route = Arc::new(route);
        tasks.spawn(async move {
            let limit = Arc::new(Semaphore::new(512));
            loop {
                let (socket, _) = match listener.accept().await {
                    Ok(pair) => pair,
                    Err(error) => break Err::<(), _>(error),
                };
                let Ok(slot) = limit.clone().try_acquire_owned() else {
                    continue;
                };
                let target = route.clone();
                let ctx = context.clone();
                tokio::spawn(async move {
                    let _slot = slot;
                    if let Ok(Ok(Some((mut plain, mut secure)))) =
                        timeout(DEADLINE, connect(&target, &ctx, socket)).await
                    {
                        let _ = copy_bidirectional(&mut plain, &mut secure).await;
                    }
                });
            }
        });
    }
    if !probe && let Some(result) = tasks.join_next().await {
        result??;
        bail!("listener stopped")
    }
    Ok(())
}
