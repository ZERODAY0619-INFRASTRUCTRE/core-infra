//! Prometheus text exposition on a private, authenticated listener.
use super::metrics::Shared;
use crate::application::schedule::PrefillGate;
use crate::domains::telemetry::{CLASSES, COMPONENTS, Counters, ERRORS_5XX, Histogram, OUTCOMES};
use http_body_util::Full;
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{self, HeaderValue},
    server::conn::http1,
    service,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    convert::Infallible,
    fmt::Write,
    io,
    net::Ipv4Addr,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};
use tokio::{net::TcpListener, sync::Semaphore};

pub struct Backend {
    pub name: String,
    pub pressure: Shared,
    pub gate: Option<Arc<PrefillGate>>,
    pub counters: Arc<Counters>,
}

fn family(out: &mut String, name: &str, kind: &str, help: &str) {
    let _ = writeln!(
        out,
        "# HELP continuum_adaptive_{name} {help}\n# TYPE continuum_adaptive_{name} {kind}"
    );
}

fn histogram(out: &mut String, name: &str, backend: &Backend, h: &Histogram, scale: f64) {
    let labels = format!("backend=\"{}\"", backend.name);
    let mut total = 0;
    for (i, bin) in h.bins.iter().enumerate() {
        total += bin.load(Ordering::Relaxed);
        let le = h
            .bounds
            .get(i)
            .map_or_else(|| "+Inf".to_owned(), |v| (*v as f64 / scale).to_string());
        let _ = writeln!(
            out,
            "continuum_adaptive_{name}_bucket{{{labels},le=\"{le}\"}} {total}"
        );
    }
    let _ = writeln!(
        out,
        "continuum_adaptive_{name}_sum{{{labels}}} {}",
        h.sum.load(Ordering::Relaxed) as f64 / scale
    );
    let _ = writeln!(out, "continuum_adaptive_{name}_count{{{labels}}} {total}");
}

fn render(routes: &[Backend]) -> String {
    // Live exposition payload is ~62.5 KB; pre-allocate to avoid repeated reallocations.
    let mut output = String::with_capacity(64 * 1024);
    let now = Instant::now();
    macro_rules! scalar {
        ($name:literal,$kind:literal,$help:literal,$route:ident,$value:expr) => {
            family(&mut output, $name, $kind, $help);
            for $route in routes {
                let _ = writeln!(
                    output,
                    concat!("continuum_adaptive_", $name, "{{backend=\"{}\"}} {}"),
                    $route.name, $value
                );
            }
        };
    }
    macro_rules! counter {
        ($name:literal,$field:ident,$help:literal) => {
            scalar!(
                $name,
                "counter",
                $help,
                b,
                b.counters.$field.load(Ordering::Relaxed)
            );
        };
    }
    scalar!(
        "in_flight",
        "gauge",
        "Active chat requests.",
        b,
        b.counters.active.load(Ordering::Relaxed)
    );
    scalar!(
        "streams",
        "gauge",
        "Active SSE response bodies.",
        b,
        b.counters.streaming.load(Ordering::Relaxed)
    );
    counter!("requests_total", requests, "Accepted chat requests.");
    counter!(
        "response_timeouts_total",
        response_timeouts,
        "Upstream response header timeouts."
    );
    counter!(
        "prefill_queue_timeouts_total",
        prefill_queue_timeouts,
        "Chat requests timed out while waiting in the prefill admission queue."
    );
    counter!(
        "prefill_shed_total",
        prefill_shed,
        "Chat requests shed before queueing because predicted wait exceeded deadline."
    );
    counter!(
        "prefix_hit_total",
        prefix_hits,
        "Chat requests whose prompt prefix matched a recent turn for incremental prefill estimation."
    );
    counter!(
        "gateway_errors_total",
        gateway_errors,
        "Upstream connection or protocol failures before headers."
    );
    counter!(
        "budget_capped_total",
        capped,
        "Initial SSE budgets clipped at the configured ceiling."
    );
    counter!(
        "fallback_total",
        fallback,
        "Streams started without fresh router load data."
    );
    counter!(
        "response_bytes_total",
        response_bytes,
        "SSE payload bytes after preamble removal."
    );
    counter!(
        "data_frames_total",
        data_frames,
        "Transport frames containing at least one SSE data field."
    );
    counter!(
        "preamble_bytes_total",
        preamble_bytes,
        "Leading SSE comment and blank line bytes removed."
    );
    macro_rules! group {
        ($name:literal,$label:literal,$values:expr,$field:ident,$help:literal) => {
            family(&mut output, $name, "counter", $help);
            for route in routes {
                for (value, entry) in $values.iter().zip(&route.counters.$field) {
                    let _ = writeln!(
                        output,
                        concat!(
                            "continuum_adaptive_",
                            $name,
                            "{{backend=\"{}\",",
                            $label,
                            "=\"{}\"}} {}"
                        ),
                        route.name,
                        value,
                        entry.load(Ordering::Relaxed)
                    );
                }
            }
        };
    }
    group!(
        "stream_ends_total",
        "outcome",
        OUTCOMES,
        outcomes,
        "SSE transport endings. DONE is not proof of application success."
    );
    group!(
        "responses_total",
        "class",
        CLASSES,
        statuses,
        "Chat response headers by status class. 4xx excludes 429."
    );
    group!(
        "upstream_5xx_total",
        "code",
        ERRORS_5XX,
        errors_5xx,
        "Upstream 5xx response headers broken down by HTTP status code."
    );
    group!(
        "budget_component_seconds_total",
        "component",
        COMPONENTS,
        components,
        "Initial SSE budget components before clipping."
    );
    macro_rules! distribution {
        ($name:literal,$field:ident,$scale:expr,$help:literal) => {
            family(&mut output, $name, "histogram", $help);
            for b in routes {
                histogram(&mut output, $name, b, &b.counters.$field, $scale);
            }
        };
    }
    distribution!(
        "input_bytes",
        input,
        1.0,
        "Forwarded chat body size when response headers arrive."
    );
    distribution!(
        "budget_seconds",
        budget,
        1.0,
        "Initial per-stream first-byte budget after clipping."
    );
    distribution!(
        "chunk_budget_seconds",
        chunk_budget,
        1.0,
        "Per-stream chunk-interval budget when the first SSE data arrives."
    );
    distribution!(
        "prefill_queue_seconds",
        prefill_queue,
        1000.0,
        "Wait time in the prefill admission queue before upstream dispatch."
    );
    distribution!(
        "headers_seconds",
        headers,
        1000.0,
        "Chat dispatch to upstream headers."
    );
    distribution!(
        "first_data_seconds",
        first,
        1000.0,
        "Chat dispatch to first SSE data field."
    );
    distribution!(
        "gap_seconds",
        gaps,
        1000.0,
        "Gaps between observed data-bearing frames."
    );
    distribution!(
        "duration_seconds",
        duration,
        1000.0,
        "Chat dispatch to SSE body release including drops."
    );
    distribution!(
        "longest_gap_seconds",
        longest_gap,
        1000.0,
        "Maximum measured idle interval per released SSE body including initial wait."
    );
    distribution!(
        "timeout_idle_seconds",
        idle_on_timeout,
        1000.0,
        "Idle duration at first data or gap timeout."
    );
    let stats: Vec<_> = routes
        .iter()
        .map(|b| {
            b.pressure
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .snapshot(now)
        })
        .collect();
    for (i, (name, help)) in [
        ("router_fresh", "One if router load data is fresh."),
        ("router_age_seconds", "Age of last usable backend scrape."),
        ("router_in_flight", "Router in-flight gauge when fresh."),
        (
            "ttft_ewma_seconds",
            "Recent streamed first-token mean after smoothing.",
        ),
        ("ttft_penalty_seconds", "Current first-token adjustment."),
        ("router_samples_total", "Accepted backend samples."),
        (
            "router_misses_total",
            "Scrapes with no usable backend sample.",
        ),
        (
            "gap_ewma_seconds",
            "Recent per-stream max inter-chunk gap mean after smoothing.",
        ),
        ("gap_penalty_seconds", "Current inter-chunk gap adjustment."),
        (
            "ttft_mad_seconds",
            "Recent streamed first-token mean absolute deviation.",
        ),
        (
            "gap_mad_seconds",
            "Recent per-stream max inter-chunk gap mean absolute deviation.",
        ),
        (
            "gap_peak_seconds",
            "Decaying recent peak inter-chunk gap across streams.",
        ),
        (
            "active_stall_seconds",
            "Longest current mid-stream silent wait among active SSE streams.",
        ),
        (
            "local_ttft_p50_seconds",
            "Median admission to first SSE data time.",
        ),
        (
            "local_ttft_p90_seconds",
            "90th percentile admission to first SSE data time.",
        ),
        (
            "local_ttft_p95_seconds",
            "95th percentile admission to first SSE data time.",
        ),
        (
            "gap_gradient",
            "Short-term to long-term inter-chunk gap gradient for proactive congestion control.",
        ),
        (
            "tbt_pressure",
            "Two-phase inter-token latency pressure combining active streams and short-term gap.",
        ),
    ]
    .iter()
    .enumerate()
    {
        family(
            &mut output,
            name,
            if name.ends_with("_total") {
                "counter"
            } else {
                "gauge"
            },
            help,
        );
        for (route, values) in routes.iter().zip(&stats) {
            let _ = writeln!(
                output,
                "continuum_adaptive_{name}{{backend=\"{}\"}} {}",
                route.name, values[i]
            );
        }
    }
    let gates: Vec<_> = routes
        .iter()
        .map(|b| {
            b.gate
                .as_ref()
                .map_or([0.0, 0.0, 0.0, 0.0, 0.0], |gate| gate.snapshot(now))
        })
        .collect();
    for (i, (name, help)) in [
        (
            "prefill_active_bytes",
            "Total input bytes of requests currently in prefill.",
        ),
        (
            "prefill_queued",
            "Chat requests currently waiting in the prefill queue.",
        ),
        (
            "prefill_effective_budget_bytes",
            "Current dynamic prefill admission byte budget.",
        ),
        (
            "active_kv_bytes",
            "Estimated active KV cache bytes across all in-flight inference requests.",
        ),
        (
            "drr_clients",
            "Number of distinct clients currently queued in the DRR scheduler.",
        ),
    ]
    .iter()
    .enumerate()
    {
        family(&mut output, name, "gauge", help);
        for (route, values) in routes.iter().zip(&gates) {
            let _ = writeln!(
                output,
                "continuum_adaptive_{name}{{backend=\"{}\"}} {}",
                route.name, values[i]
            );
        }
    }
    output
}

fn respond(
    req: &Request<impl Sized>,
    token: &HeaderValue,
    routes: &[Backend],
) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    if req.method() != Method::GET || req.uri() != "/metrics" {
        *response.status_mut() = StatusCode::NOT_FOUND;
    } else if req.headers().get(header::AUTHORIZATION) != Some(token) {
        *response.status_mut() = StatusCode::UNAUTHORIZED;
        response
            .headers_mut()
            .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    } else {
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
        );
        *response.body_mut() = Full::new(Bytes::from(render(routes)));
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub async fn serve(port: u16, token: HeaderValue, routes: Vec<Backend>) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
    let routes = Arc::new(routes);
    let slots = Arc::new(Semaphore::new(8));
    loop {
        let permit = slots
            .clone()
            .acquire_owned()
            .await
            .map_err(io::Error::other)?;
        let (socket, _) = listener.accept().await?;
        let routes = routes.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let handler = service::service_fn(move |req: Request<Incoming>| {
                std::future::ready(Ok::<_, Infallible>(respond(&req, &token, &routes)))
            });
            let mut builder = http1::Builder::new();
            builder
                .keep_alive(false)
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(3));
            let _ = tokio::time::timeout(
                Duration::from_secs(8),
                builder.serve_connection(TokioIo::new(socket), handler),
            )
            .await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Backend, render, respond};
    use hyper::{
        Request, StatusCode,
        header::{self, HeaderValue},
    };
    use std::sync::atomic::Ordering;

    #[test]
    fn rejects_unauthenticated_or_unexpected_requests() {
        let token = HeaderValue::from_static("Bearer fixture");
        for (path, auth, expected) in [
            ("/metrics", "", StatusCode::UNAUTHORIZED),
            ("/metrics", "Bearer other", StatusCode::UNAUTHORIZED),
            ("/metrics?debug", "Bearer fixture", StatusCode::NOT_FOUND),
            ("/metrics", "Bearer fixture", StatusCode::OK),
        ] {
            let req = Request::get(path)
                .header(header::AUTHORIZATION, auth)
                .body(())
                .unwrap();
            assert_eq!(respond(&req, &token, &[]).status(), expected);
        }
    }

    #[test]
    fn histogram_buckets_are_cumulative_and_routes_stay_separate() {
        let routes = ["a", "b"].map(|name| Backend {
            name: name.to_owned(),
            pressure: Default::default(),
            gate: None,
            counters: Default::default(),
        });
        let counts = &routes[0].counters;
        for value in [60, 75, 180] {
            counts.budget.record(value);
        }
        counts.status(429);
        assert_eq!(counts.statuses[2].load(Ordering::Relaxed), 0);
        let text = render(&routes);
        for sample in [
            r#"budget_seconds_bucket{backend="a",le="60"} 1"#,
            r#"budget_seconds_bucket{backend="a",le="75"} 2"#,
            r#"budget_seconds_bucket{backend="a",le="+Inf"} 3"#,
            r#"budget_seconds_count{backend="b"} 0"#,
            r#"budget_seconds_sum{backend="a"} 315"#,
            r#"responses_total{backend="a",class="429"} 1"#,
        ] {
            assert!(text.contains(sample), "{sample}");
        }
    }
}
