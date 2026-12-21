//! The same validated topology drives runtime YAML generation and HTTP listeners.
use std::collections::{BTreeMap, BTreeSet};
use std::io;

pub const PATH: &str = "/etc/continuum/adaptive.conf";
#[derive(Debug, Clone)]
pub struct Route {
    pub name: String,
    pub listener: u16,
    pub target: u16,
}
#[derive(Debug, Clone, Copy)]
pub struct Policy {
    pub minimum: u64,
    pub maximum: u64,
    pub step_bytes: usize,
    pub step: u64,
    pub peer: u64,
    pub peer_limit: usize,
    pub grace: u64,
    pub delay_limit: u64,
    pub weight: f64,
    pub stale: u64,
    pub expiry: u64,
    pub interval: u64,
}
#[derive(Debug, Clone, Copy)]
pub struct Server {
    pub metrics: u16,
    pub scrape_timeout: u64,
    pub metrics_max: usize,
    pub workers: Option<usize>,
    pub connections: usize,
    pub header: u64,
    pub response: u64,
    pub guard: u64,
    pub policy: Policy,
}
pub struct Settings {
    pub routes: Vec<Route>,
    pub server: Server,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid adaptive configuration")
}
pub fn parse(text: &str) -> io::Result<Settings> {
    let mut values = BTreeMap::new();
    let mut ports = BTreeSet::new();
    let mut routes = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
    {
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        let (key, value) = (key.trim(), value.trim());
        if values.insert(key, value).is_some() {
            return Err(invalid());
        }
    }
    for (key, value) in values.iter().filter(|(key, _)| key.starts_with("route.")) {
        let name = key.strip_prefix("route.").ok_or_else(invalid)?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|v| v.is_ascii_alphanumeric() || b"._-".contains(&v))
        {
            return Err(invalid());
        }
        let mut pair = value.split_whitespace();
        let mut port = || {
            pair.next()
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|n| *n > 0 && ports.insert(*n))
                .ok_or_else(invalid)
        };
        let listener = port()?;
        let target = port()?;
        if pair.next().is_some() {
            return Err(invalid());
        }
        routes.push(Route {
            name: name.to_owned(),
            listener,
            target,
        });
    }
    values.retain(|key, _| !key.starts_with("route."));
    let workers = match values.remove("worker_threads") {
        None | Some("auto") => None,
        Some(raw) => Some(
            raw.parse::<usize>()
                .ok()
                .filter(|v| (1..=64).contains(v))
                .ok_or_else(invalid)?,
        ),
    };
    let mut get = |name: &str, max: u64| {
        values
            .remove(name)
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| *n > 0 && *n <= max)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("missing or invalid {name}"),
                )
            })
    };
    let policy = Policy {
        minimum: get("minimum_seconds", 299)?,
        maximum: get("maximum_seconds", 299)?,
        step_bytes: get("step_bytes", 10485760)? as usize,
        step: get("step_seconds", 300)?,
        peer: get("peer_seconds", 300)?,
        peer_limit: get("peer_limit", 4096)? as usize,
        grace: get("ttft_grace_seconds", 300)?,
        delay_limit: get("ttft_limit_seconds", 300)?,
        weight: get("recent_percent", 100)? as f64 / 100.,
        stale: get("stale_seconds", 3600)?,
        expiry: get("ttft_expiry_seconds", 3600)?,
        interval: get("scrape_seconds", 300)?,
    };
    let server = Server {
        workers,
        metrics: get("metrics_port", 65535)? as u16,
        scrape_timeout: get("scrape_timeout_seconds", 120)?,
        metrics_max: get("metrics_max_bytes", 16777216)? as usize,
        connections: get("connections_per_route", 4096)? as usize,
        header: get("header_seconds", 600)?,
        response: get("response_seconds", 3600)?,
        guard: get("router_seconds", 300)?,
        policy,
    };
    if routes.is_empty()
        || !values.is_empty()
        || !ports.insert(server.metrics)
        || policy.minimum > policy.maximum
        || policy.maximum >= server.guard
        || policy.stale <= policy.interval + server.scrape_timeout
    {
        return Err(invalid());
    }
    Ok(Settings { routes, server })
}

#[test]
fn reject_unknown_duplicates_cycles_and_inverted_limits() {
    let text = include_str!("../../../adaptive.conf.example");
    for invalid in [
        format!("{text}typo=1"),
        format!("{text}metrics_port=9999"),
        text.replace("39091", "39086"),
        text.replace("39096", "9090"),
        text.replace("39091", "0.0.0.0:39091"),
        text.replace("195", "180"),
        text.replace("minimum_seconds = 60", "minimum_seconds = 181"),
    ] {
        assert!(parse(&invalid).is_err());
    }
}

#[test]
fn worker_setting_is_optional_and_bounded() {
    let text = include_str!("../../../adaptive.conf.example");
    assert_eq!(parse(text).unwrap().server.workers, None);
    assert_eq!(
        parse(&text.replace("worker_threads = auto", ""))
            .unwrap()
            .server
            .workers,
        None
    );
    assert_eq!(
        parse(&text.replace("auto", "4")).unwrap().server.workers,
        Some(4)
    );
    for value in ["0", "65", "unknown"] {
        assert!(parse(&text.replace("auto", value)).is_err());
    }
}
