//! Exercise the real ingress on loopback without connecting to an application or the tailnet.
use anyhow::{Context, Result, ensure};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

struct Ingress(Child);

impl Drop for Ingress {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn loopback() -> Result<TcpListener> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?)
}

fn receive(ingress: &mut Ingress, backend: TcpListener, port: u16) -> Result<Vec<String>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut request = loop {
        ensure!(ingress.0.try_wait()?.is_none(), "Caddy exited");
        if let Ok(socket) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) {
            break socket;
        }
        ensure!(Instant::now() < deadline, "ingress did not start");
        sleep(Duration::from_millis(25));
    };
    request.write_all(
        b"GET /api/health HTTP/1.1\r\nHost: portal.invalid\r\n\
        X-Forwarded-For: ::1\r\nX-Forwarded-For: ::2\r\nX-Real-IP: ::2\r\n\
        Forwarded: for=untrusted\r\nCF-Connecting-IP: ::2\r\n\
        X-Forwarded-Host: untrusted.invalid\r\nX-Forwarded-Proto: https\r\n\r\n",
    )?;
    backend.set_nonblocking(true)?;
    let peer = loop {
        if let Ok((socket, _)) = backend.accept() {
            break socket;
        }
        ensure!(Instant::now() < deadline, "wrong loopback destination");
        sleep(Duration::from_millis(25));
    };
    peer.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(peer);
    let mut lines = Vec::new();
    for line in reader.by_ref().lines() {
        let line = line?;
        if line.is_empty() {
            break;
        }
        lines.push(line.to_ascii_lowercase());
    }
    reader
        .get_mut()
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")?;
    Ok(lines)
}

#[test]
#[ignore = "requires the deployment Caddy binary on PATH"]
fn direct_ingress_replaces_both_clients_forwarded_identity() -> Result<()> {
    let mut config = include_str!("../management/Caddyfile").to_owned();
    let mut reserved = Vec::new();
    let mut routes = Vec::new();
    for (listener, tunnel) in [("22901", "21901"), ("22902", "21902")] {
        let socket = loopback()?;
        let port = socket.local_addr()?.port();
        let backend = loopback()?;
        let target = backend.local_addr()?.port();
        let import = format!("import management {listener} {tunnel}");
        ensure!(config.contains(&import), "management route changed");
        config = config.replace(&import, &format!("import management {port} {target}"));
        routes.push((port, backend));
        reserved.push(socket);
    }
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("Caddyfile");
    std::fs::write(&file, config)?;
    drop(reserved);
    let mut ingress = Ingress(
        Command::new("caddy")
            .args(["run", "--config"])
            .arg(file)
            .env("ADMIN_ADDRESS", "127.0.0.1")
            .env("ADMIN_PEERS", "127.0.0.1/32")
            .env("HOME", dir.path())
            .stdin(Stdio::null())
            .spawn()
            .context("start test ingress")?,
    );
    for (port, backend) in routes {
        let headers = receive(&mut ingress, backend, port)?;
        for (name, value) in [
            ("x-forwarded-for", "127.0.0.1"),
            ("x-real-ip", "127.0.0.1"),
            ("x-forwarded-host", "portal.invalid"),
            ("x-forwarded-proto", "http"),
        ] {
            let prefix = format!("{name}: ");
            let values: Vec<_> = headers
                .iter()
                .filter_map(|line| line.strip_prefix(&prefix))
                .collect();
            assert_eq!(values, [value], "{name}");
        }
        assert!(!headers.iter().any(|line|
            line.starts_with("forwarded:") || line.starts_with("cf-connecting-ip:")));
    }
    Ok(())
}
