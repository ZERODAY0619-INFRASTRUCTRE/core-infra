use crate::domains::pressure::{Pressure, Sample};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{Request, StatusCode, body::Bytes, client::conn::http1, header::HeaderValue};
use hyper_util::rt::TokioIo;
use std::{
    fs, io,
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{net::TcpStream, time};

pub type Shared = Arc<Mutex<Pressure>>;

struct Observation {
    sample: Sample,
    seconds_per_byte: [Option<f64>; 3],
}

fn sample(text: &str, backend: &str) -> Option<Observation> {
    let mut gauges = [[None; 3]; 3];
    let label = format!("backend=\"{backend}\"");
    let mut active = None;
    let mut sum = None;
    let mut count = None;
    for line in text.lines().filter(|s| s.starts_with("continuum_backend_")) {
        let Some((metric, rest)) = line.split_once('{') else {
            continue;
        };
        let Some((labels, value)) = rest.split_once('}') else {
            continue;
        };
        if !labels.split(',').any(|s| s == label) {
            continue;
        }
        let keys = [
            "continuum_backend_prefill_tokens_per_second",
            "continuum_backend_prompt_tokens_per_byte",
            "continuum_backend_kv_cache_hit_ratio",
        ];
        if let Some(index) = keys.iter().position(|key| *key == metric) {
            if let Some(bucket) = ["size=\"small\"", "size=\"medium\"", "size=\"large\""]
                .iter()
                .position(|key| labels.split(',').any(|s| s == *key))
            {
                gauges[bucket][index] = value.trim().parse::<f64>().ok().filter(|v| v.is_finite());
            }
            continue;
        }
        let token = labels
            .split(',')
            .any(|s| s == "source=\"streamed_first_token\"");
        match metric {
            "continuum_backend_http_in_flight" => {
                active = Some(value.trim().parse::<usize>().ok()?)
            }
            "continuum_backend_ttft_seconds_count" if token => {
                count = Some(value.trim().parse::<u64>().ok()?)
            }
            "continuum_backend_ttft_seconds_sum" if token => {
                sum = value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.)
            }
            _ => {}
        }
    }
    let seconds_per_byte = gauges.map(|group| {
        let [Some(rate), Some(density), Some(hit)] = group else {
            return None;
        };
        if rate <= 0. || density <= 0. || !(0.0..=1.0).contains(&hit) {
            return None;
        }
        let cost = density * (1. - hit) / rate;
        cost.is_finite().then_some(cost)
    });
    Some(Observation {
        seconds_per_byte,
        sample: Sample {
            active: active?,
            ttft: count.zip(sum),
        },
    })
}

async fn scrape(
    conn: &mut Option<http1::SendRequest<Empty<Bytes>>>,
    token: &HeaderValue,
    server: routing_policy::settings::Server,
) -> Option<Bytes> {
    if conn.as_ref().is_none_or(|c| !c.is_ready()) {
        let socket = TcpStream::connect((Ipv4Addr::LOCALHOST, server.metrics))
            .await
            .ok()?;
        let (sender, connection) = http1::handshake(TokioIo::new(socket)).await.ok()?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        *conn = Some(sender);
    }
    let req = Request::get("/metrics")
        .header("Host", format!("127.0.0.1:{}", server.metrics))
        .header("Authorization", token)
        .body(Empty::<Bytes>::new())
        .ok()?;
    let res = match conn.as_mut()?.send_request(req).await {
        Ok(res) => res,
        Err(_) => {
            *conn = None;
            return None;
        }
    };
    if res.status() != StatusCode::OK {
        *conn = None;
        return None;
    }
    Some(
        Limited::new(res.into_body(), server.metrics_max)
            .collect()
            .await
            .ok()?
            .to_bytes(),
    )
}

pub fn start(
    config: &routing_policy::settings::Settings,
) -> io::Result<(Vec<Shared>, HeaderValue)> {
    let server = config.server;
    let names: Vec<_> = config.routes.iter().map(|r| r.name.clone()).collect();
    let raw = fs::read_to_string(
        std::env::var_os("METRICS_TOKEN_FILE")
            .unwrap_or_else(|| "/run/secrets/metrics-token".into()),
    )?;
    let value = raw.trim_end();
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::Error::other("invalid scrape credential"));
    }
    let mut token = HeaderValue::from_str(&format!("Bearer {value}")).map_err(io::Error::other)?;
    token.set_sensitive(true);
    let snapshots: Vec<_> = names
        .iter()
        .map(|_| Arc::new(Mutex::new(Pressure::new(server.policy))))
        .collect();
    let targets = snapshots.clone();
    let exporter_token = token.clone();
    tokio::spawn(async move {
        let mut conn = None;
        loop {
            let response = time::timeout(
                Duration::from_secs(server.scrape_timeout),
                scrape(&mut conn, &token, server),
            )
            .await
            .ok()
            .flatten();
            let text = response
                .as_deref()
                .and_then(|bytes| str::from_utf8(bytes).ok());
            for (target, name) in targets.iter().zip(&names) {
                let current = text.and_then(|payload| sample(payload, name));
                if let Ok(mut state) = target.lock() {
                    if let Some(value) = current {
                        let now = Instant::now();
                        state.rates = value.seconds_per_byte.map(|rate| rate.map(|r| (now, r)));
                        state.update(now, value.sample);
                        state.changed.notify_one();
                    } else {
                        state.misses += 1;
                    }
                }
            }
            time::sleep(Duration::from_secs(server.policy.interval)).await;
        }
    });
    Ok((snapshots, exporter_token))
}

#[test]
fn only_streamed_samples_for_selected_backend() {
    let text = r#"continuum_backend_http_in_flight{backend="one",http_version="auto"} 4
continuum_backend_ttft_seconds_count{backend="one",source="response_headers"} 77
continuum_backend_ttft_seconds_count{backend="two",source="streamed_first_token"} 66
continuum_backend_ttft_seconds_count{backend="one",source="streamed_first_token"} 3
continuum_backend_ttft_seconds_sum{backend="one",source="streamed_first_token"} 69.2"#;
    let current = sample(text, "one").unwrap().sample;
    assert_eq!(current.active, 4);
    assert_eq!(current.ttft, Some((3, 69.2)));
    assert!(sample(text, "two").is_none());
}

#[test]
fn prefill_estimates_use_matching_fresh_gauges() {
    let text = r#"continuum_backend_http_in_flight{backend="one"} 1
continuum_backend_prefill_tokens_per_second{backend="one",size="small"} 1000
continuum_backend_prompt_tokens_per_byte{backend="one",size="small"} 0.5
continuum_backend_kv_cache_hit_ratio{backend="two",size="small"} 0.1
continuum_backend_kv_cache_hit_ratio{backend="one",size="small"} 0.8"#;
    let mut p = Pressure::default();
    let now = Instant::now();
    p.rates = sample(text, "one")
        .unwrap()
        .seconds_per_byte
        .map(|v| v.map(|r| (now, r)));
    assert!((p.rates[0].unwrap().1 - 0.0001).abs() < 1e-10);
    assert_ne!(p.cost(now, 10000), 10000);
    assert_eq!(p.cost(now + Duration::from_secs(31), 10000), 10000);
    assert_eq!(
        sample(&text.replace("0.8", "NaN"), "one")
            .unwrap()
            .seconds_per_byte,
        [None; 3]
    );
}
