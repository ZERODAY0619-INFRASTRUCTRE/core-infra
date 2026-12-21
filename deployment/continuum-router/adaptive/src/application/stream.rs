use crate::domains::{idle, telemetry::Counters};
use crate::infrastructure::metrics::Shared;
use crate::infrastructure::sse::{Done, Events, Preamble};
use http_body_util::{BodyExt, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Body, Bytes, Frame};
use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use tokio::time::{self, Duration, Instant};

const IDLE_ERROR: &[u8] = concat!(
    "data: {\"error\":{\"message\":\"Backend stream idle budget exceeded\",",
    "\"type\":\"timeout_error\",\"code\":\"stream_idle_timeout\",\"param\":null}}\n\n"
)
.as_bytes();

pub type Output = UnsyncBoxBody<Bytes, io::Error>;

pub struct RequestLoad {
    counters: Arc<Counters>,
    started: Instant,
    pressure: Shared,
    policy: routing_policy::settings::Policy,
    pub bytes: Arc<AtomicUsize>,
}

impl RequestLoad {
    pub fn begin(counters: Arc<Counters>, pressure: Shared) -> Self {
        counters.active.fetch_add(1, Ordering::Relaxed);
        counters.requests.fetch_add(1, Ordering::Relaxed);
        let policy = pressure.lock().unwrap_or_else(|e| e.into_inner()).policy;
        Self {
            counters,
            started: Instant::now(),
            policy,
            pressure,
            bytes: Arc::default(),
        }
    }
    fn components(&self) -> [u64; 4] {
        let (peers, delay) = self
            .pressure
            .lock()
            .map(|state| state.estimate(std::time::Instant::now()))
            .unwrap_or_default();
        idle::components(
            self.policy,
            self.bytes.load(Ordering::Relaxed),
            self.counters
                .active
                .load(Ordering::Relaxed)
                .saturating_sub(1)
                .max(peers),
            delay,
        )
    }
}

impl RequestLoad {
    fn allowance(&self) -> Duration {
        idle::allowance(self.policy, self.components())
    }
    pub fn headers(&self, status: u16) {
        self.counters.headers.elapsed(self.started.elapsed());
        self.counters.status(status);
        self.counters
            .input
            .record(self.bytes.load(Ordering::Relaxed) as u64);
    }
}

struct Observation<'a> {
    request: &'a RequestLoad,
    outcome: usize,
    longest: Duration,
    done: Done,
}

impl<'a> Observation<'a> {
    fn begin(request: &'a RequestLoad) -> Self {
        let counters = &request.counters;
        counters.streaming.fetch_add(1, Ordering::Relaxed);
        let parts = request.components();
        for (total, value) in counters.components.iter().zip(parts) {
            total.fetch_add(value, Ordering::Relaxed);
        }
        let seconds = idle::allowance(request.policy, parts).as_secs();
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
            request,
            outcome: 5,
            longest: Duration::ZERO,
            done: Done::default(),
        }
    }
}

impl Drop for Observation<'_> {
    fn drop(&mut self) {
        let counters = &self.request.counters;
        counters.streaming.fetch_sub(1, Ordering::Relaxed);
        counters.outcomes[self.outcome].fetch_add(1, Ordering::Relaxed);
        counters.duration.elapsed(self.request.started.elapsed());
        counters.longest_gap.elapsed(self.longest);
    }
}

// The response owns the lease until completion or downstream cancellation.
impl Drop for RequestLoad {
    fn drop(&mut self) {
        self.counters.active.fetch_sub(1, Ordering::Relaxed);
    }
}

pub fn relay<B>(mut body: B, load: Option<RequestLoad>, sse: bool) -> Output
where
    B: Body<Data = Bytes> + Unpin + Send + 'static,
    B::Error: Send + 'static,
{
    let frames = async_stream::stream! {
        let mut observation = load.as_ref().filter(|_| sse).map(Observation::begin);
        let mut first=true;
        let mut events = Events::default();
        let mut preamble = Preamble::default();
        let mut last = Instant::now();
        // Data only advances the idle deadline. Refresh the shared pressure estimate
        // when the timer fires instead of taking a mutex for every token.
        let interval = load.as_ref().map_or(Duration::ZERO, |request| {
            Duration::from_secs(request.policy.interval.min(request.policy.minimum))
        });
        let check = time::sleep_until(last + interval);
        tokio::pin!(check);
        loop {
            let frame = if let Some(request) = load.as_ref().filter(|_| sse) {
                tokio::select! {
                    biased;
                    _ = &mut check => {
                        let deadline = last + request.allowance();
                        let now = Instant::now();
                        if now < deadline {
                            check.as_mut().reset(deadline.min(now + interval));
                            continue;
                        }
                        if let Some(obs)=&mut observation {
                            obs.outcome=if first {2}else{3};
                            request.counters.idle_on_timeout.elapsed(last.elapsed());
                            obs.longest=obs.longest.max(last.elapsed());
                        }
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
                        if let Some(obs)=&mut observation {
                            obs.request.counters.preamble_bytes.fetch_add(skip as u64,Ordering::Relaxed);
                        }
                        if skip == data.len() { continue; }
                        if skip > 0 { *data = data.slice(skip..); }
                        let progress=events.observe(data);
                        if let Some(obs)=&mut observation {
                            let counters=&obs.request.counters;
                            counters.response_bytes.fetch_add(data.len() as u64,Ordering::Relaxed);
                            obs.done.observe(data);
                            if obs.done.seen {obs.outcome=0;}
                            if progress {
                                counters.data_frames.fetch_add(1,Ordering::Relaxed);
                                if first {counters.first.elapsed(obs.request.started.elapsed());}
                                else {counters.gaps.elapsed(last.elapsed());}
                                obs.longest=obs.longest.max(last.elapsed());
                            }
                        }
                        if progress {last=Instant::now();first=false;}
                    }
                    yield Ok(value);
                }
                Some(Err(_)) => {
                    if let Some(obs)=&mut observation {obs.outcome=4;}
                    yield Err(io::Error::other("upstream body interrupted"));
                    break;
                }
                None => {if let Some(obs)=&mut observation && !obs.done.seen {obs.outcome=1;} break},
            }
        }
    };
    StreamBody::new(frames).boxed_unsync()
}

#[cfg(test)]
mod tests {
    use super::RequestLoad;
    use crate::domains::pressure::Sample;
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
        assert_eq!(load.allowance(), Duration::from_secs(130));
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
        assert_eq!(bytes, "data: first\n\ndata: [DONE]\n\n");
        assert_eq!(counters.active.load(Ordering::Relaxed), 0);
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
