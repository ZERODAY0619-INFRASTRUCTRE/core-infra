//! The same validated topology drives runtime YAML generation and HTTP listeners.
use std::collections::{BTreeMap, BTreeSet};
use std::io;

pub const PATH: &str = "/etc/continuum/adaptive.conf";
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthCheck {
    pub endpoint: String,
    pub timeout: u64,
    pub interval: u64,
    pub warmup_interval: u64,
}

#[derive(Debug, Clone)]
pub struct Route {
    pub name: String,
    pub listener: u16,
    pub target: u16,
    pub health: Option<HealthCheck>,
    pub replay_disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_attempts: u64,
    pub initial_delay_ms: u64,
    pub max_delay_seconds: u64,
    pub timeout_seconds: u64,
    pub status_codes: Vec<u16>,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelAggregation {
    pub cache_ttl_seconds: u64,
    pub background_refresh_seconds: u64,
    pub allow_force_refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValkeyBackend {
    pub port: u16,
    pub tls: bool,
    pub pool_size: u64,
    pub key_prefix: String,
    pub connect_timeout_ms: u64,
    pub command_timeout_ms: u64,
    pub fallback_to_memory: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheBackend {
    Memory { capacity: u64 },
    Redis(ValkeyBackend),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseCache {
    pub ttl_seconds: u64,
    pub max_response_bytes: usize,
    pub max_stream_buffer_bytes: usize,
    pub backend: CacheBackend,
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
    pub gap_delay_limit: u64,
    pub weight: f64,
    pub stale: u64,
    pub expiry: u64,
    pub gap_expiry: u64,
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
    pub retry: Option<RetryPolicy>,
    pub model_aggregation: Option<ModelAggregation>,
    pub response_cache: Option<ResponseCache>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid adaptive configuration")
}

fn optional_bool(values: &mut BTreeMap<&str, &str>, name: &str, default: bool) -> io::Result<bool> {
    match values.remove(name) {
        None => Ok(default),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid boolean {name}"),
        )),
    }
}

fn valid_endpoint(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
}

fn valid_key_prefix(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":-_./".contains(&b))
}

pub fn valkey_secret(input: &str) -> Option<&str> {
    let trimmed = input.trim_end_matches(['\r', '\n']);
    (trimmed.len() >= 32
        && trimmed.len() <= 256
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
    .then_some(trimmed)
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
            health: None,
            replay_disabled: false,
        });
    }
    values.retain(|key, _| !key.starts_with("route."));
    let health_entries: Vec<_> = values
        .iter()
        .filter(|(k, _)| k.starts_with("health."))
        .map(|(k, v)| (*k, *v))
        .collect();
    for (key, value) in health_entries {
        let name = key.strip_prefix("health.").ok_or_else(invalid)?;
        let route = routes
            .iter_mut()
            .find(|r| r.name == name)
            .ok_or_else(invalid)?;
        let mut parts = value.split_whitespace();
        let endpoint = parts
            .next()
            .filter(|s| valid_endpoint(s))
            .ok_or_else(invalid)?
            .to_owned();
        let timeout = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| (1..=60).contains(n))
            .ok_or_else(invalid)?;
        let interval = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| (5..=86_400).contains(n))
            .ok_or_else(invalid)?;
        let warmup_interval = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|n| (1..=interval).contains(n))
            .ok_or_else(invalid)?;
        if parts.next().is_some() {
            return Err(invalid());
        }
        route.health = Some(HealthCheck {
            endpoint,
            timeout,
            interval,
            warmup_interval,
        });
    }
    values.retain(|key, _| !key.starts_with("health."));

    let replay_entries: Vec<_> = values
        .iter()
        .filter(|(k, _)| k.starts_with("replay."))
        .map(|(k, v)| (*k, *v))
        .collect();
    for (key, value) in replay_entries {
        let name = key.strip_prefix("replay.").ok_or_else(invalid)?;
        let route = routes
            .iter_mut()
            .find(|r| r.name == name)
            .ok_or_else(invalid)?;
        if value != "disabled" {
            return Err(invalid());
        }
        route.replay_disabled = true;
    }
    values.retain(|key, _| !key.starts_with("replay."));

    let retry = if values.contains_key("retry_max_attempts") {
        let max_attempts = required(&mut values, "retry_max_attempts", 10)?;
        let initial_delay_ms = optional(&mut values, "retry_initial_delay_ms", 10, 10_000, 100)?;
        let max_delay_seconds = optional(&mut values, "retry_max_delay_seconds", 1, 60, 5)?;
        let timeout_seconds = optional(&mut values, "retry_timeout_seconds", 1, 120, 5)?;
        let status_codes = match values.remove("retry_status_codes") {
            None => vec![502, 503],
            Some(raw) => raw
                .split(',')
                .map(|part| {
                    part.trim()
                        .parse::<u16>()
                        .ok()
                        .filter(|code| (400..=599).contains(code))
                        .ok_or_else(invalid)
                })
                .collect::<io::Result<Vec<_>>>()?,
        };
        let errors = match values.remove("retry_errors") {
            None => vec!["connection_error".to_owned()],
            Some(raw) => raw
                .split(',')
                .map(|part| {
                    let token = part.trim();
                    if matches!(
                        token,
                        "connection_error" | "timeout" | "server_error" | "rate_limited"
                    ) {
                        Ok(token.to_owned())
                    } else {
                        Err(invalid())
                    }
                })
                .collect::<io::Result<Vec<_>>>()?,
        };
        if status_codes.is_empty() || errors.is_empty() {
            return Err(invalid());
        }
        Some(RetryPolicy {
            max_attempts,
            initial_delay_ms,
            max_delay_seconds,
            timeout_seconds,
            status_codes,
            errors,
        })
    } else {
        None
    };

    let model_aggregation = if values.contains_key("model_cache_ttl_seconds") {
        let cache_ttl_seconds = optional(&mut values, "model_cache_ttl_seconds", 10, 86_400, 300)?;
        let background_refresh_seconds = optional(
            &mut values,
            "model_background_refresh_seconds",
            5,
            86_400,
            60,
        )?;
        let allow_force_refresh = optional_bool(&mut values, "model_allow_force_refresh", false)?;
        Some(ModelAggregation {
            cache_ttl_seconds,
            background_refresh_seconds,
            allow_force_refresh,
        })
    } else {
        None
    };

    let response_cache = match values.remove("response_cache_backend") {
        None | Some("off") => {
            for unused in [
                "response_cache_capacity",
                "response_cache_ttl_seconds",
                "response_cache_max_response_bytes",
                "response_cache_max_stream_buffer_bytes",
                "valkey_port",
                "valkey_tls",
                "valkey_pool_size",
                "valkey_key_prefix",
                "valkey_connect_timeout_ms",
                "valkey_command_timeout_ms",
                "valkey_fallback_to_memory",
            ] {
                if values.contains_key(unused) {
                    return Err(invalid());
                }
            }
            None
        }
        Some(kind @ ("memory" | "redis")) => {
            let ttl_seconds = optional(&mut values, "response_cache_ttl_seconds", 5, 86_400, 300)?;
            let max_response_bytes = optional(
                &mut values,
                "response_cache_max_response_bytes",
                1024,
                10_485_760,
                262_144,
            )? as usize;
            let max_stream_buffer_bytes = optional(
                &mut values,
                "response_cache_max_stream_buffer_bytes",
                1024,
                10_485_760,
                1_048_576,
            )? as usize;
            let backend = if kind == "memory" {
                let capacity = optional(&mut values, "response_cache_capacity", 1, 100_000, 128)?;
                CacheBackend::Memory { capacity }
            } else {
                let _ = values.remove("response_cache_capacity");
                let port = optional(&mut values, "valkey_port", 1, 65_535, 6380)? as u16;
                if !ports.insert(port) {
                    return Err(invalid());
                }
                let tls = optional_bool(&mut values, "valkey_tls", true)?;
                let pool_size = optional(&mut values, "valkey_pool_size", 1, 64, 4)?;
                let key_prefix = match values.remove("valkey_key_prefix") {
                    None => "cr:resp:".to_owned(),
                    Some(raw) if valid_key_prefix(raw) => raw.to_owned(),
                    Some(_) => return Err(invalid()),
                };
                let connect_timeout_ms =
                    optional(&mut values, "valkey_connect_timeout_ms", 100, 30_000, 3000)?;
                let command_timeout_ms =
                    optional(&mut values, "valkey_command_timeout_ms", 50, 30_000, 1000)?;
                let fallback_to_memory =
                    optional_bool(&mut values, "valkey_fallback_to_memory", true)?;
                CacheBackend::Redis(ValkeyBackend {
                    port,
                    tls,
                    pool_size,
                    key_prefix,
                    connect_timeout_ms,
                    command_timeout_ms,
                    fallback_to_memory,
                })
            };
            Some(ResponseCache {
                ttl_seconds,
                max_response_bytes,
                max_stream_buffer_bytes,
                backend,
            })
        }
        Some(_) => return Err(invalid()),
    };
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
    let delay_limit = required(&mut values, "ttft_limit_seconds", 300)?;
    let gap_delay_limit = optional(&mut values, "gap_limit_seconds", 0, 300, delay_limit)?;
    let expiry = required(&mut values, "ttft_expiry_seconds", 3600)?;
    let gap_expiry = optional(&mut values, "gap_expiry_seconds", 1, 3600, expiry)?;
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
        delay_limit,
        gap_delay_limit,
        weight: required(&mut values, "recent_percent", 100)? as f64 / 100.,
        stale: required(&mut values, "stale_seconds", 3600)?,
        expiry,
        gap_expiry,
        interval: required(&mut values, "scrape_seconds", 300)?,
    };
    let guard = required(&mut values, "router_seconds", 300)?;
    let first_byte_guard = optional(&mut values, "router_first_byte_seconds", 1, 540, guard)?;
    let prefill_bytes_budget = optional(
        &mut values,
        "prefill_bytes_budget",
        0,
        4_800_000_000,
        1_048_576,
    )?
    .try_into()
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "prefill_bytes_budget exceeds usize",
        )
    })?;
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
    Ok(Settings {
        routes,
        server,
        retry,
        model_aggregation,
        response_cache,
    })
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
                && !l.starts_with("gap_")
                && !l.starts_with("health.")
                && !l.starts_with("replay.")
                && !l.starts_with("retry_")
                && !l.starts_with("model_")
                && !l.starts_with("response_cache_")
                && !l.starts_with("valkey_")
        })
        .collect::<Vec<_>>()
        .join("\n");
    let legacy = parse(&stripped).unwrap();
    assert_eq!(legacy.server.policy.first_byte_minimum, 60);
    assert_eq!(legacy.server.policy.first_byte_maximum, 180);
    assert_eq!(legacy.server.first_byte_guard, 195);
    assert_eq!(legacy.server.prefill_bytes_budget, 1_048_576);
    assert_eq!(legacy.server.aging_seconds, 60);
    assert_eq!(legacy.server.policy.gap_delay_limit, 45);
    assert_eq!(legacy.server.policy.gap_expiry, 120);
    assert!(legacy.retry.is_none());
    assert!(legacy.model_aggregation.is_none());
    assert!(legacy.response_cache.is_none());

    let budget = "prefill_bytes_budget = 4800000000";
    let disabled = parse(&text.replace(budget, "prefill_bytes_budget = 0")).unwrap();
    assert_eq!(disabled.server.prefill_bytes_budget, 0);
    let one_gb = text.replace(budget, "prefill_bytes_budget = 1000000000");
    assert_eq!(
        parse(&one_gb).unwrap().server.prefill_bytes_budget,
        1_000_000_000
    );
    assert!(parse(&text.replace(budget, "prefill_bytes_budget = 4800000001")).is_err());

    let full = parse(text).unwrap();
    assert_eq!(full.server.prefill_bytes_budget, 4_800_000_000);
    assert_eq!(full.server.policy.gap_delay_limit, 120);
    assert_eq!(full.server.policy.gap_expiry, 600);
    assert!(full.routes.iter().all(|r| r.health.is_some()));
    assert!(
        full.routes
            .iter()
            .find(|r| r.name == "baze-example")
            .unwrap()
            .replay_disabled
    );
    assert_eq!(full.retry.as_ref().unwrap().max_attempts, 1);
    assert_eq!(
        full.model_aggregation.as_ref().unwrap().cache_ttl_seconds,
        300
    );
    assert!(matches!(
        full.response_cache.as_ref().unwrap().backend,
        CacheBackend::Memory { capacity: 128 }
    ));

    let redis_cfg = text.replace(
        "response_cache_backend = memory",
        "response_cache_backend = redis\nvalkey_port = 6380\nvalkey_tls = true",
    );
    let redis = parse(&redis_cfg).unwrap();
    assert!(matches!(
        redis.response_cache.as_ref().unwrap().backend,
        CacheBackend::Redis(ValkeyBackend {
            port: 6380,
            tls: true,
            ..
        })
    ));
    assert!(parse(&redis_cfg.replace("valkey_port = 6380", "valkey_port = 9090")).is_err());
    assert!(valkey_secret("a".repeat(32).as_str()).is_some());
    assert!(valkey_secret("short").is_none());
    assert!(valkey_secret(&format!("{}@bad", "a".repeat(32))).is_none());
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
