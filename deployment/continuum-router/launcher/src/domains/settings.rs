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
    pub first_byte_minimum: u64,
    pub first_byte_maximum: u64,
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
    pub first_byte_guard: u64,
    pub prefill_bytes_budget: usize,
    pub aging_seconds: u64,
    pub policy: Policy,
}
pub struct Settings {
    pub routes: Vec<Route>,
    pub server: Server,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid adaptive configuration")
}
fn required(values: &mut BTreeMap<&str, &str>, name: &str, max: u64) -> io::Result<u64> {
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
}

fn optional(
    values: &mut BTreeMap<&str, &str>,
    name: &str,
    min: u64,
    max: u64,
    default: u64,
) -> io::Result<u64> {
    match values.remove(name) {
        None => Ok(default),
        Some(raw) => raw
            .parse::<u64>()
            .ok()
            .filter(|n| *n >= min && *n <= max)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("missing or invalid {name}"),
                )
            }),
    }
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
    let minimum = required(&mut values, "minimum_seconds", 299)?;
    let maximum = required(&mut values, "maximum_seconds", 299)?;
    let first_byte_minimum = optional(&mut values, "first_byte_minimum_seconds", 1, 539, minimum)?;
    let first_byte_maximum = optional(&mut values, "first_byte_maximum_seconds", 1, 539, maximum)?;
    let policy = Policy {
        minimum,
        maximum,
        first_byte_minimum,
        first_byte_maximum,
        step_bytes: required(&mut values, "step_bytes", 10485760)? as usize,
        step: required(&mut values, "step_seconds", 300)?,
        peer: required(&mut values, "peer_seconds", 300)?,
        peer_limit: required(&mut values, "peer_limit", 4096)? as usize,
        grace: required(&mut values, "ttft_grace_seconds", 300)?,
        delay_limit: required(&mut values, "ttft_limit_seconds", 300)?,
        weight: required(&mut values, "recent_percent", 100)? as f64 / 100.,
        stale: required(&mut values, "stale_seconds", 3600)?,
        expiry: required(&mut values, "ttft_expiry_seconds", 3600)?,
        interval: required(&mut values, "scrape_seconds", 300)?,
    };
    let guard = required(&mut values, "router_seconds", 300)?;
    let first_byte_guard = optional(&mut values, "router_first_byte_seconds", 1, 540, guard)?;
    let prefill_bytes_budget = optional(
        &mut values,
        "prefill_bytes_budget",
        0,
        67_108_864,
        1_048_576,
    )? as usize;
    let aging_seconds = optional(&mut values, "aging_seconds", 1, 600, 60)?;
    let server = Server {
        workers,
        metrics: required(&mut values, "metrics_port", 65535)? as u16,
        scrape_timeout: required(&mut values, "scrape_timeout_seconds", 120)?,
        metrics_max: required(&mut values, "metrics_max_bytes", 16777216)? as usize,
        connections: required(&mut values, "connections_per_route", 4096)? as usize,
        header: required(&mut values, "header_seconds", 600)?,
        response: required(&mut values, "response_seconds", 3600)?,
        guard,
        first_byte_guard,
        prefill_bytes_budget,
        aging_seconds,
        policy,
    };
    if routes.is_empty()
        || !values.is_empty()
        || !ports.insert(server.metrics)
        || policy.minimum > policy.maximum
        || policy.maximum >= server.guard
        || policy.first_byte_minimum > policy.first_byte_maximum
        || policy.first_byte_maximum >= server.first_byte_guard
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
        text.replace("router_seconds = 195", "router_seconds = 180"),
        text.replace(
            "router_first_byte_seconds = 255",
            "router_first_byte_seconds = 240",
        ),
        text.replace("\nminimum_seconds = 60", "\nminimum_seconds = 181"),
        text.replace(
            "first_byte_minimum_seconds = 60",
            "first_byte_minimum_seconds = 241",
        ),
        text.replace("aging_seconds = 60", "aging_seconds = 0"),
    ] {
        assert!(parse(&invalid).is_err());
    }
}

#[test]
fn optional_first_byte_and_scheduler_settings_preserve_compatibility() {
    let text = include_str!("../../../adaptive.conf.example");
    let stripped: String = text
        .lines()
        .filter(|l| {
            !l.starts_with("first_byte_")
                && !l.starts_with("router_first_byte_")
                && !l.starts_with("prefill_bytes_budget")
                && !l.starts_with("aging_seconds")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let legacy = parse(&stripped).unwrap();
    assert_eq!(legacy.server.policy.first_byte_minimum, 60);
    assert_eq!(legacy.server.policy.first_byte_maximum, 180);
    assert_eq!(legacy.server.first_byte_guard, 195);
    assert_eq!(legacy.server.prefill_bytes_budget, 1_048_576);
    assert_eq!(legacy.server.aging_seconds, 60);

    let disabled =
        parse(&text.replace("prefill_bytes_budget = 1048576", "prefill_bytes_budget = 0")).unwrap();
    assert_eq!(disabled.server.prefill_bytes_budget, 0);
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
