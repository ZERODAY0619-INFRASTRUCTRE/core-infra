use crate::application::schedule::{PrefillGate, PrefillPermit};
use crate::domains::{
    idle::{self, Phase},
    telemetry::Counters,
};
use crate::infrastructure::metrics::Shared;
use crate::infrastructure::sse::{Done, Events, Preamble};
use http_body_util::{BodyExt, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Body, Bytes, Frame};
use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use tokio::time::{self, Duration, Instant};

static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);

const IDLE_ERROR: &[u8] = concat!(
    "data: {\"error\":{\"message\":\"Backend stream idle budget exceeded\",",
    "\"type\":\"timeout_error\",\"code\":\"stream_idle_timeout\",\"param\":null}}\n\n"
)
.as_bytes();
const KEEP_ALIVE: &[u8] = b": keep-alive\n\n";
const KEEP_ALIVE_INTERVAL: Duration = Duration::from_secs(15);

pub type Output = UnsyncBoxBody<Bytes, io::Error>;

pub struct RequestLoad {
    stream_id: u64,
    counters: Arc<Counters>,
    pub started: Instant,
    pressure: Shared,
    gate: Option<Arc<PrefillGate>>,
    permit: Option<PrefillPermit>,
    policy: routing_policy::settings::Policy,
    admitted: Instant,
    stall_reported: bool,
    pub bytes: Arc<AtomicUsize>,
}

impl RequestLoad {
    pub fn begin(counters: Arc<Counters>, pressure: Shared) -> Self {
        counters.active.fetch_add(1, Ordering::Relaxed);
        counters.requests.fetch_add(1, Ordering::Relaxed);
        let policy = pressure.lock().unwrap_or_else(|e| e.into_inner()).policy;
        Self {
            stream_id: NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed),
            counters,
            started: Instant::now(),
            policy,
            pressure,
            gate: None,
            permit: None,
            admitted: Instant::now(),
            stall_reported: false,
            bytes: Arc::default(),
        }
    }

    pub fn with_gate(mut self, gate: Arc<PrefillGate>) -> Self {
        self.gate = Some(gate);
        self
    }

    pub fn set_permit(&mut self, permit: PrefillPermit) {
        self.admitted = Instant::now();
        self.permit = Some(permit);
    }

    pub fn timeout(&self) {
        if let Ok(mut state) = self.pressure.lock() {
            state.timeout(std::time::Instant::now());
        }
    }
    pub fn release_prefill(&mut self) {
        if let Some(permit) = self.permit.as_mut() {
            permit.release();
        }
    }

    fn peer_prefill_bytes(&self) -> usize {
        let Some(gate) = &self.gate else {
            return 0;
        };
        let own = self.permit.as_ref().map_or(0, PrefillPermit::bytes);
        gate.active_bytes().saturating_sub(own)
    }

    fn components(&self, phase: Phase) -> [u64; 4] {
        let (peers, delay) = self
            .pressure
            .lock()
            .map(|state| match phase {
                Phase::FirstByte => state.first_delay(
                    std::time::Instant::now(),
                    self.bytes.load(Ordering::Relaxed),
                ),
                Phase::ChunkInterval => state.delay_for(std::time::Instant::now(), phase),
            })
            .unwrap_or_default();
        idle::components(
            self.policy,
            phase,
            self.bytes.load(Ordering::Relaxed),
            self.counters
                .active
                .load(Ordering::Relaxed)
                .saturating_sub(1)
                .max(peers),
            self.peer_prefill_bytes(),
            delay,
        )
    }
}

impl RequestLoad {
    pub fn allowance(&self, phase: Phase) -> Duration {
        idle::allowance(self.policy, phase, self.components(phase))
    }

    pub fn observe_gap(&self, gap: Duration) {
        if let Ok(mut state) = self.pressure.lock() {
            state.observe_gap(std::time::Instant::now(), gap);
        }
    }

    pub fn observe_gap_peak(&self, gap: Duration) {
        if let Ok(mut state) = self.pressure.lock() {
            state.observe_gap_peak(std::time::Instant::now(), gap);
        }
    }

    pub fn report_active_stall(&mut self, elapsed: Duration) {
        if let Ok(mut state) = self.pressure.lock() {
            state.report_active_stall(self.stream_id, elapsed);
            self.stall_reported = true;
        }
    }

    pub fn clear_active_stall(&mut self) {
        if self.stall_reported {
            if let Ok(mut state) = self.pressure.lock() {
                state.clear_active_stall(self.stream_id);
            }
            self.stall_reported = false;
        }
    }

    pub fn headers(&self, status: u16) {
        self.counters.headers.elapsed(self.started.elapsed());
        self.counters.status(status);
        self.counters
            .input
            .record(self.bytes.load(Ordering::Relaxed) as u64);
    }
}

struct Observation {
    counters: Arc<Counters>,
    pressure: Shared,
    started: Instant,
    outcome: usize,
    longest: Duration,
    done: Done,
}

impl Observation {
    fn begin(request: &RequestLoad) -> Self {
        let counters = &request.counters;
        counters.streaming.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut p) = request.pressure.lock() {
            p.stream_started();
        }
        let parts = request.components(Phase::FirstByte);
        for (total, value) in counters.components.iter().zip(parts) {
            total.fetch_add(value, Ordering::Relaxed);
        }
        let seconds = idle::allowance(request.policy, Phase::FirstByte, parts).as_secs();
        counters.budget.record(seconds);
        if parts.iter().sum::<u64>() > seconds {
            counters.capped.fetch_add(1, Ordering::Relaxed);
        }
        if !request
            .pressure
            .lock()
            .is_ok_and(|p| p.fresh(std::time::Instant::now()))
        {
            counters.fallback.fetch_add(1, Ordering::Relaxed);
        }
        Self {
            counters: Arc::clone(counters),
            pressure: request.pressure.clone(),
            started: request.started,
            outcome: 5,
            longest: Duration::ZERO,
            done: Done::default(),
        }
    }
}

impl Drop for Observation {
    fn drop(&mut self) {
        if let Ok(mut p) = self.pressure.lock() {
            p.stream_ended();
        }
        self.counters.streaming.fetch_sub(1, Ordering::Relaxed);
        self.counters.outcomes[self.outcome].fetch_add(1, Ordering::Relaxed);
        self.counters.duration.elapsed(self.started.elapsed());
        self.counters.longest_gap.elapsed(self.longest);
    }
}

// The response owns the lease until completion or downstream cancellation.
impl Drop for RequestLoad {
    fn drop(&mut self) {
        self.clear_active_stall();
        self.release_prefill();
        self.counters.active.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn relay<B>(mut body: B, mut load: Option<RequestLoad>, sse: bool) -> Output
where
    B: Body<Data = Bytes> + Unpin + Send + 'static,
    B::Error: Send + 'static,
{
    let frames = async_stream::stream! {
        let mut observation = load.as_ref().filter(|_| sse).map(Observation::begin);
        let mut first = true;
        let mut events = Events::default();
        let mut preamble = Preamble::default();
        let mut max_chunk_gap = Duration::ZERO;
        let mut saw_chunk_gap = false;
        // Measure the first-byte budget from request dispatch so queue and header wait count.
        let mut last = load.as_ref().map_or_else(Instant::now, |request| request.started);
        let mut last_keep_alive = Instant::now();
        let mut peak = load
            .as_ref()
            .filter(|_| sse)
            .map_or(Duration::ZERO, |request| request.allowance(Phase::FirstByte));
        // Data only advances the idle deadline. Refresh the shared pressure estimate
        // when the timer fires instead of taking a mutex for every token.
        let interval = load.as_ref().map_or(Duration::ZERO, |request| {
            Duration::from_secs(
                request
                    .policy
                    .interval
                    .min(request.policy.minimum)
                    .min(request.policy.first_byte_minimum),
            )
        });
        let check = time::sleep_until((last + peak).min(Instant::now() + interval));
        tokio::pin!(check);
        loop {
            let frame = if sse && let Some(request) = load.as_mut() {
                tokio::select! {
                    biased;
                    _ = &mut check => {
                        let phase = if first {
                            Phase::FirstByte
                        } else {
                            Phase::ChunkInterval
                        };
                        let idle = last.elapsed();
                        // Report live mid-stream stalls to tighten prefill admission without
                        // extending this stream's own idle deadline.
                        if !first && idle > Duration::from_secs(request.policy.grace) {
                            request.report_active_stall(idle);
                        }
                        // Keep a monotonic high-water mark per silent gap so a finishing peer
                        // cannot abruptly shrink the deadline right as the backend frees up.
                        peak = peak.max(request.allowance(phase));
                        let deadline = last + peak;
                        let now = Instant::now();
                        if now < deadline {
                            // Emit SSE keep-alive including during first-byte wait so front proxies
                            // (e.g., Cloudflare 100s limit) keep the stream alive without affecting TTFT metrics.
                            if events.boundary()
                                && now.saturating_duration_since(last_keep_alive)
                                    >= KEEP_ALIVE_INTERVAL
                            {
                                last_keep_alive = now;
                                yield Ok(Frame::data(Bytes::from_static(KEEP_ALIVE)));
                            }
                            check.as_mut().reset(deadline.min(now + interval));
                            continue;
                        }
                        if let Some(obs) = &mut observation {
                            obs.outcome = if first { 2 } else { 3 };
                            obs.counters.idle_on_timeout.elapsed(idle);
                            obs.longest = obs.longest.max(idle);
                        }
                        request.timeout();request.clear_active_stall();
                        if events.boundary() {
                            yield Ok(Frame::data(Bytes::from_static(IDLE_ERROR)));
                        } else {
                            yield Err(io::ErrorKind::TimedOut.into());
                        }
                        break;
                    }
                    value = body.frame() => value,
                }
            } else {
                body.frame().await
            };
            match frame {
                Some(Ok(mut value)) => {
                    if sse && let Some(data) = value.data_mut() {
                        let skip = preamble.skip(data);
                        if let Some(obs) = &mut observation {
                            obs.counters.preamble_bytes.fetch_add(skip as u64, Ordering::Relaxed);
                        }
                        if skip == data.len() {
                            continue;
                        }
                        if skip > 0 {
                            *data = data.slice(skip..);
                        }
                        let progress = events.observe(data);
                        let gap = last.elapsed();
                        if let Some(obs) = &mut observation {
                            obs.counters.response_bytes.fetch_add(data.len() as u64, Ordering::Relaxed);
                            obs.done.observe(data);
                            if obs.done.seen {
                                obs.outcome = 0;
                            }
                            if progress {
                                obs.counters.data_frames.fetch_add(1, Ordering::Relaxed);
                                if first {
                                    obs.counters.first.elapsed(obs.started.elapsed());
                                } else {
                                    obs.counters.gaps.elapsed(gap);
                                }
                                obs.longest = obs.longest.max(gap);
                            }
                        }
                        if progress {
                            if let Some(request) = load.as_mut() {
                                if first {
                                    if sse && let Ok(mut state)=request.pressure.lock(){
                                        state.observe_first(std::time::Instant::now(),request.bytes.load(Ordering::Relaxed),request.admitted.elapsed().as_secs_f64());
                                    }
                                    request.release_prefill();
                                } else {
                                    saw_chunk_gap = true;
                                    max_chunk_gap = max_chunk_gap.max(gap);
                                    request.clear_active_stall();
                                    // Surface completed multi-second pauses immediately without
                                    // diluting the per-stream gap EWMA with fast token frames.
                                    if gap > Duration::from_secs(request.policy.grace) {
                                        request.observe_gap_peak(gap);
                                    }
                                }
                                peak = request.allowance(Phase::ChunkInterval);
                                if first && let Some(obs) = &mut observation {
                                    obs.counters.chunk_budget.record(peak.as_secs());
                                }
                            } else {
                                peak = Duration::ZERO;
                            }
                            last = Instant::now();
                            last_keep_alive = last;
                            first = false;
                            if sse {
                                check.as_mut().reset((last + peak).min(last + interval));
                            }
                        }
                    }
                    yield Ok(value);
                }
                Some(Err(_)) => {
                    if let Some(obs) = &mut observation {
                        obs.outcome = 4;
                    }
                    yield Err(io::Error::other("upstream body interrupted"));
                    break;
                }
                None => {
                    if saw_chunk_gap && let Some(request) = load.as_ref() {
                        request.observe_gap(max_chunk_gap);
                    }
                    if let Some(obs) = &mut observation && !obs.done.seen {
                        obs.outcome = 1;
                    }
                    break;
                }
            }
        }
    };
    StreamBody::new(frames).boxed_unsync()
}

#[cfg(test)]
mod tests {
    use super::RequestLoad;
    use crate::domains::{idle::Phase, pressure::Sample};
    use crate::infrastructure::metrics::Shared;
    use http_body_util::{BodyExt, StreamBody};
    use hyper::body::{Bytes, Frame};
    use std::sync::{Arc, atomic::Ordering};
    use std::time::{Duration, Instant};

    #[test]
    fn combines_load_without_counting_a_request_twice() {
        let counters = Arc::new(super::Counters::default());
        counters.active.store(2, Ordering::Relaxed);
        let p = Shared::default();
        for (count, seconds) in [(2, 10.), (3, 40.)] {
            p.lock().unwrap().update(
                Instant::now(),
                Sample {
                    active: 4,
                    ttft: Some((count, seconds)),
                },
            );
        }
        let load = RequestLoad::begin(counters.clone(), p);
        load.bytes.store(128 * 1024, Ordering::Relaxed);
        assert_eq!(load.allowance(Phase::FirstByte), Duration::from_secs(130));
        assert_eq!(
            load.allowance(Phase::ChunkInterval),
            Duration::from_secs(130)
        );
        drop(load);
        assert_eq!(counters.active.load(Ordering::Relaxed), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn comments_do_not_extend_the_deadline() {
        let counters = Arc::new(super::Counters::default());
        let load = RequestLoad::begin(counters.clone(), Shared::default());
        let body = StreamBody::new(async_stream::stream! {
            loop {
                tokio::time::sleep(Duration::from_secs(7)).await;
                yield Ok::<_,std::io::Error>(Frame::data(Bytes::from_static(b": ping\n\n")));
            }
        });
        let start = tokio::time::Instant::now();
        let bytes = super::relay(Box::pin(body), Some(load), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(start.elapsed(), Duration::from_secs(60));
        assert!(String::from_utf8_lossy(&bytes).contains("timeout_error"));
        assert_eq!(counters.active.load(Ordering::Relaxed), 0);
        assert_eq!(counters.outcomes[2].load(Ordering::Relaxed), 1);
    }
}

#[cfg(test)]
mod timing_tests {
    use super::RequestLoad;
    use crate::infrastructure::metrics::Shared;
    use http_body_util::{BodyExt, StreamBody};
    use hyper::body::{Bytes, Frame};
    use std::sync::{Arc, atomic::Ordering};
    use tokio::time::{self, Duration};

    #[tokio::test(start_paused = true)]
    async fn no_synthetic_first_token_and_long_prompt_survives_gap() {
        let counters = Arc::new(super::Counters::default());
        let load = RequestLoad::begin(counters.clone(), Shared::default());
        load.bytes.store(128 * 1024, Ordering::Relaxed);
        let body = StreamBody::new(async_stream::stream! {
            time::sleep(Duration::from_secs(22)).await;
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(65)).await;
            yield Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")));
        });
        let bytes = super::relay(Box::pin(body), Some(load), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(": keep-alive\n\n"));
        assert_eq!(
            text.replace(": keep-alive\n\n", ""),
            "data: first\n\ndata: [DONE]\n\n"
        );
        assert_eq!(counters.active.load(Ordering::Relaxed), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn peer_completion_does_not_shrink_first_byte_deadline() {
        let counters = Arc::new(super::Counters::default());
        counters.active.store(1, Ordering::Relaxed);
        let load = RequestLoad::begin(counters.clone(), Shared::default());
        let drop_peer = counters.clone();
        tokio::spawn(async move {
            time::sleep(Duration::from_secs(55)).await;
            drop_peer.active.fetch_sub(1, Ordering::Relaxed);
        });
        let body = StreamBody::new(async_stream::stream! {
            time::sleep(Duration::from_secs(65)).await;
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            yield Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")));
        });
        let bytes = super::relay(Box::pin(body), Some(load), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains(": keep-alive\n\n"));
        assert_eq!(
            text.replace(": keep-alive\n\n", ""),
            "data: first\n\ndata: [DONE]\n\n"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn first_byte_uses_higher_ceiling_and_releases_prefill_on_first_data() {
        let counters = Arc::new(super::Counters::default());
        let pressure = Shared::default();
        let gate = super::PrefillGate::new(1_048_576, 60, pressure.clone());
        let mut load = RequestLoad::begin(counters.clone(), pressure).with_gate(gate.clone());
        let permit = gate
            .acquire(1_600_000, load.started, Duration::from_secs(10), || {
                Duration::from_secs(240)
            })
            .await
            .unwrap();
        load.set_permit(permit);
        load.bytes.store(1_600_000, Ordering::Relaxed);
        assert_eq!(gate.active_bytes(), 1_600_000);

        let body = StreamBody::new(async_stream::stream! {
            time::sleep(Duration::from_secs(210)).await;
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(185)).await;
            yield Ok(Frame::data(Bytes::from_static(b"data: late\n\n")));
        });
        let mut stream = super::relay(Box::pin(body), Some(load), true);
        let mut saw_keep_alive = false;
        let first_frame = loop {
            let chunk = stream.frame().await.unwrap().unwrap().into_data().unwrap();
            if chunk == ": keep-alive\n\n" {
                saw_keep_alive = true;
                continue;
            }
            break chunk;
        };
        assert!(saw_keep_alive);
        assert_eq!(first_frame, "data: first\n\n");
        // Prefill capacity is released as soon as the first data frame arrives.
        assert_eq!(gate.active_bytes(), 0);

        // Subsequent inter-chunk silence still honors the tighter 180s chunk_interval ceiling.
        let rest = stream.collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&rest).contains("timeout_error"));
        assert_eq!(counters.outcomes[3].load(Ordering::Relaxed), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn observed_chunk_gaps_adapt_subsequent_chunk_interval() {
        let counters = Arc::new(super::Counters::default());
        let pressure = Shared::default();

        let load1 = RequestLoad::begin(counters.clone(), pressure.clone());
        let body1 = StreamBody::new(async_stream::stream! {
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(20)).await;
            yield Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")));
        });
        let out1 = super::relay(Box::pin(body1), Some(load1), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            String::from_utf8_lossy(&out1).replace(": keep-alive\n\n", ""),
            "data: first\n\ndata: [DONE]\n\n"
        );

        // Short prompt now receives +15s chunk_interval headroom from the observed 20s gap.
        let load2 = RequestLoad::begin(counters.clone(), pressure);
        let body2 = StreamBody::new(async_stream::stream! {
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(70)).await;
            yield Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")));
        });
        let out2 = super::relay(Box::pin(body2), Some(load2), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            String::from_utf8_lossy(&out2).replace(": keep-alive\n\n", ""),
            "data: first\n\ndata: [DONE]\n\n"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn trailing_fast_tokens_do_not_dilute_observed_tail_gap() {
        let counters = Arc::new(super::Counters::default());
        let pressure = Shared::default();

        // Stream 1 hits a 45s mid-stream stall (e.g. buffered tool call) then emits 25 fast tokens.
        let load1 = RequestLoad::begin(counters.clone(), pressure.clone());
        let body1 = StreamBody::new(async_stream::stream! {
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(45)).await;
            for _ in 0..25 {
                time::sleep(Duration::from_millis(50)).await;
                yield Ok(Frame::data(Bytes::from_static(b"data: tok\n\n")));
            }
            yield Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")));
        });
        let _ = super::relay(Box::pin(body1), Some(load1), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();

        // Stream 2 must still see the 45s tail pause (+40s headroom => 100s budget) and survive 90s.
        let load2 = RequestLoad::begin(counters.clone(), pressure);
        let body2 = StreamBody::new(async_stream::stream! {
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(90)).await;
            yield Ok(Frame::data(Bytes::from_static(b"data: [DONE]\n\n")));
        });
        let out2 = super::relay(Box::pin(body2), Some(load2), true)
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            String::from_utf8_lossy(&out2).replace(": keep-alive\n\n", ""),
            "data: first\n\ndata: [DONE]\n\n"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn active_decode_stall_tightens_prefill_without_extending_own_deadline() {
        let counters = Arc::new(super::Counters::default());
        let pressure = Shared::default();
        let gate = super::PrefillGate::new(1_048_576, 60, pressure.clone());
        let load = RequestLoad::begin(counters.clone(), pressure.clone()).with_gate(gate.clone());

        let body = StreamBody::new(async_stream::stream! {
            yield Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(90)).await;
            yield Ok(Frame::data(Bytes::from_static(b"data: late\n\n")));
        });
        let mut stream = super::relay(Box::pin(body), Some(load), true);
        let first_frame = stream.frame().await.unwrap().unwrap().into_data().unwrap();
        assert_eq!(first_frame, "data: first\n\n");

        // Advance past multiple 10s check ticks so the live decode stall is reported.
        let rest_task = tokio::spawn(async move { stream.collect().await.unwrap().to_bytes() });
        time::advance(Duration::from_secs(35)).await;
        tokio::task::yield_now().await;
        let mid_budget = gate.snapshot(std::time::Instant::now())[2] as usize;
        assert!(
            mid_budget < 1_048_576,
            "expected active decode stall to tighten prefill budget, got {mid_budget}"
        );

        // Stream must still time out at its own 60s budget without self-extending, then clear stall.
        time::advance(Duration::from_secs(30)).await;
        let rest = rest_task.await.unwrap();
        assert!(String::from_utf8_lossy(&rest).contains("timeout_error"));
        assert_eq!(counters.outcomes[3].load(Ordering::Relaxed), 1);
        assert_eq!(
            gate.snapshot(std::time::Instant::now())[2] as usize,
            131_072
        );
    }
}

#[tokio::test]
async fn preserves_pi_tool_deltas_and_usage_after_finish() {
    use http_body_util::Full;
    let payload = concat!(
        "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"plan\"}}]}\r\n\r\n",
        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0}]}}]}\n\n",
        "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        "data: {\"choices\":[],\"usage\":{\"total_tokens\":25}}\n\n",
        "data: [DONE]\n\n"
    );
    let input = Full::new(Bytes::from(format!(": wait\r\n\r\n{payload}")));
    let output = relay(input, None, true).collect().await.unwrap().to_bytes();
    assert_eq!(output, payload);
}

#[tokio::test(start_paused = true)]
async fn distinguish_gap_timeout_from_cancelled_stream() {
    let counters = Arc::new(Counters::default());
    for cancel in [true, false] {
        let load = RequestLoad::begin(counters.clone(), Shared::default());
        let body = StreamBody::new(async_stream::stream! {
            yield Ok::<_,io::Error>(Frame::data(Bytes::from_static(b"data: first\n\n")));
            time::sleep(Duration::from_secs(80)).await;
        });
        let mut stream = relay(Box::pin(body), Some(load), true);
        assert!(stream.frame().await.is_some());
        if !cancel {
            let bytes = stream.collect().await.unwrap().to_bytes();
            assert!(String::from_utf8_lossy(&bytes).contains("timeout_error"));
        }
    }
    assert_eq!(counters.outcomes[3].load(Ordering::Relaxed), 1);
    assert_eq!(counters.outcomes[5].load(Ordering::Relaxed), 1);
    assert_eq!(counters.streaming.load(Ordering::Relaxed), 0);
}
