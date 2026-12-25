//! Async prefill admission gate backed by the domain priority scheduler.
use crate::domains::scheduler::Scheduler;
use crate::infrastructure::metrics::Shared;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Instant;
use tokio::sync::oneshot;
use tokio::time::{self, Duration};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcquireError {
    Timeout,
    Overloaded { retry_after: u64 },
}

const SHED_DEADLINE_RATIO: f64 = 0.8;
const CODEL_TARGET: Duration = Duration::from_secs(5);
const CODEL_INTERVAL: Duration = Duration::from_secs(15);

struct GateState {
    scheduler: Scheduler,
    // Keep ownership here until the woken task takes its permit or drops its guard.
    granted: HashMap<u64, usize>,
    waiters: HashMap<u64, (usize, oneshot::Sender<()>)>,
    codel_above_since: Option<Instant>,
}

pub struct PrefillGate {
    base_budget: usize,
    kv_budget: usize,
    active_kv_bytes: AtomicUsize,
    queued: AtomicUsize,
    pressure: Shared,
    state: Mutex<GateState>,
}

pub struct PrefillPermit {
    gate: Arc<PrefillGate>,
    bytes: usize,
    kv_bytes: usize,
    released: bool,
}

impl PrefillPermit {
    pub fn bytes(&self) -> usize {
        if self.released { 0 } else { self.bytes }
    }

    pub fn release(&mut self) {
        if !self.released {
            self.released = true;
            self.gate.release(self.bytes);
        }
    }
}

impl Drop for PrefillPermit {
    fn drop(&mut self) {
        self.release();
        self.gate.release_kv(self.kv_bytes);
    }
}

struct CancelOnDrop {
    gate: Arc<PrefillGate>,
    id: u64,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.gate.cancel_waiter(self.id);
        }
    }
}

impl PrefillGate {
    pub fn new(base_budget: usize, aging_seconds: u64, pressure: Shared) -> Arc<Self> {
        Arc::new(Self {
            base_budget,
            kv_budget: base_budget.saturating_mul(8),
            active_kv_bytes: AtomicUsize::new(0),
            queued: AtomicUsize::new(0),
            pressure,
            state: Mutex::new(GateState {
                scheduler: Scheduler::new(base_budget, aging_seconds),
                granted: HashMap::new(),
                waiters: HashMap::new(),
                codel_above_since: None,
            }),
        })
    }

    pub fn start_dispatcher(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let changed = self
            .pressure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .changed
            .clone();
        tokio::spawn(async move {
            let mut tick = time::interval(Duration::from_secs(1));
            tick.set_missed_tick_behavior(time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {_=tick.tick()=>{},_=changed.notified()=>{}}
                let Some(gate) = weak.upgrade() else { break };
                // Lock-free fast path: skip mutex acquisition when the queue is empty.
                if gate.queued.load(Ordering::Relaxed) == 0 {
                    continue;
                }
                let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
                if !state.waiters.is_empty() {
                    gate.drain_ready(&mut state, Instant::now());
                }
            }
        });
    }

    pub fn active_bytes(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .scheduler
            .active_bytes()
    }

    pub fn snapshot(&self, now: Instant) -> [f64; 5] {
        let (active_bytes, queued, clients) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.scheduler.active_bytes(),
                state.scheduler.queued(),
                state.scheduler.drr_clients(),
            )
        };
        let effective = self.effective_budget(now);
        let active_kv = self.active_kv_bytes.load(Ordering::Relaxed);
        [
            active_bytes as f64,
            queued as f64,
            effective as f64,
            active_kv as f64,
            clients as f64,
        ]
    }

    fn effective_budget(&self, now: Instant) -> usize {
        let base = self
            .pressure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .effective_prefill_budget(now, self.base_budget);
        if self.kv_budget == 0 || base == 0 {
            return base;
        }
        let kv_used = self.active_kv_bytes.load(Ordering::Relaxed);
        let threshold = (self.kv_budget as f64 * 0.7) as usize;
        if kv_used <= threshold {
            return base;
        }
        let excess = (kv_used - threshold) as f64 / (self.kv_budget - threshold).max(1) as f64;
        let factor = (1.0 - excess.clamp(0.0, 1.0)).max(0.125);
        ((base as f64 * factor).round() as usize).max(1)
    }

    fn release_kv(&self, kv_bytes: usize) {
        self.active_kv_bytes.fetch_sub(kv_bytes, Ordering::Relaxed);
    }

    fn drain_ready(&self, state: &mut GateState, now: Instant) {
        let budget = self.effective_budget(now);
        loop {
            let ready = state.scheduler.pop_ready(budget, now);
            if ready.is_empty() {
                break;
            }
            let mut reclaimed = false;
            for id in ready {
                if let Some((bytes, tx)) = state.waiters.remove(&id) {
                    if tx.send(()).is_err() {
                        state.scheduler.release(bytes);
                        reclaimed = true;
                    } else {
                        state.granted.insert(id, bytes);
                    }
                }
            }
            if !reclaimed {
                break;
            }
        }
        self.queued.store(state.waiters.len(), Ordering::Relaxed);
    }

    fn release(&self, bytes: usize) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.scheduler.release(bytes);
        self.drain_ready(&mut state, now);
    }

    fn cancel_waiter(&self, id: u64) {
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.waiters.remove(&id);
        if let Some(bytes) = state.granted.remove(&id) {
            state.scheduler.release(bytes);
        } else {
            state.scheduler.cancel(id);
        }
        self.drain_ready(&mut state, now);
    }

    #[cfg(test)]
    pub async fn acquire(
        self: &Arc<Self>,
        bytes: usize,
        started: tokio::time::Instant,
        interval: Duration,
        deadline_fn: impl FnMut() -> Duration,
    ) -> Result<PrefillPermit, AcquireError> {
        self.acquire_for(0, bytes, bytes, started, interval, deadline_fn)
            .await
    }

    pub async fn acquire_for(
        self: &Arc<Self>,
        client_key: u64,
        prefill_bytes: usize,
        kv_bytes: usize,
        started: tokio::time::Instant,
        interval: Duration,
        mut deadline_fn: impl FnMut() -> Duration,
    ) -> Result<PrefillPermit, AcquireError> {
        let bytes = prefill_bytes.max(1);
        let kv_bytes = kv_bytes.max(1);
        let now = Instant::now();
        let budget = self.effective_budget(now);
        let mut peak = deadline_fn();
        let (rx, mut guard) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.scheduler.try_acquire(bytes, budget, now) {
                self.active_kv_bytes.fetch_add(kv_bytes, Ordering::Relaxed);
                return Ok(PrefillPermit {
                    gate: Arc::clone(self),
                    bytes,
                    kv_bytes,
                    released: false,
                });
            }
            let (cost, overload_retry) = {
                let pressure = self.pressure.lock().unwrap_or_else(|e| e.into_inner());
                let cost = pressure.cost(now, bytes);
                let overload = pressure.estimate_seconds(now, bytes).and_then(|own_secs| {
                    let ahead_bytes = state
                        .waiters
                        .values()
                        .fold(state.scheduler.active_bytes(), |acc, (b, _)| {
                            acc.saturating_add(*b)
                        });
                    let ahead_secs = pressure.estimate_seconds(now, ahead_bytes).unwrap_or(0.0);
                    let limit = peak.as_secs_f64() * SHED_DEADLINE_RATIO;
                    if limit > 0.0 && ahead_secs + own_secs > limit {
                        Some((ahead_secs.ceil() as u64).clamp(1, 60))
                    } else {
                        None
                    }
                });
                (cost, overload)
            };
            if let Some(retry_after) = overload_retry {
                return Err(AcquireError::Overloaded { retry_after });
            }
            if let Some(since) = state.codel_above_since
                && now.saturating_duration_since(since) >= CODEL_INTERVAL
            {
                return Err(AcquireError::Overloaded { retry_after: 5 });
            }
            let id = state
                .scheduler
                .enqueue_for_client(client_key, bytes, cost, now);
            let (tx, rx) = oneshot::channel();
            state.waiters.insert(id, (bytes, tx));
            self.queued.store(state.waiters.len(), Ordering::Relaxed);
            self.drain_ready(&mut state, now);
            (
                rx,
                CancelOnDrop {
                    gate: Arc::clone(self),
                    id,
                    armed: true,
                },
            )
        };

        tokio::pin!(rx);
        let check = time::sleep_until(started + peak.min(interval));
        tokio::pin!(check);
        loop {
            tokio::select! {
                biased;
                result = &mut rx => {
                    self.state.lock().unwrap_or_else(|e|e.into_inner()).granted.remove(&guard.id);
                    guard.armed = false;
                    return match result {
                        Ok(()) => {
                            let sojourn = started.elapsed();
                            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                            if sojourn >= CODEL_TARGET {
                                state.codel_above_since.get_or_insert(Instant::now());
                            } else {
                                state.codel_above_since = None;
                            }
                            drop(state);
                            self.active_kv_bytes.fetch_add(kv_bytes, Ordering::Relaxed);
                            Ok(PrefillPermit {
                                gate: Arc::clone(self),
                                bytes,
                                kv_bytes,
                                released: false,
                            })
                        }
                        Err(_) => Err(AcquireError::Timeout),
                    };
                }
                _ = &mut check => {
                    peak = peak.max(deadline_fn());
                    let deadline = started + peak;
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return Err(AcquireError::Timeout);
                    }
                    check.as_mut().reset(deadline.min(now + interval));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PrefillGate;
    use crate::infrastructure::metrics::Shared;
    use tokio::time::{self, Duration, Instant};

    #[tokio::test(start_paused = true)]
    async fn small_request_admits_before_queued_giant_when_prefill_releases() {
        let gate = PrefillGate::new(1_048_576, 60, Shared::default());
        let now = Instant::now();
        let mut first = gate
            .acquire(1_100_000, now, Duration::from_secs(10), || {
                Duration::from_secs(180)
            })
            .await
            .unwrap();
        assert_eq!(gate.active_bytes(), 1_100_000);

        let g1 = gate.clone();
        let giant = tokio::spawn(async move {
            let permit = g1
                .acquire(1_045_000, now, Duration::from_secs(10), || {
                    Duration::from_secs(180)
                })
                .await
                .unwrap();
            (Instant::now(), permit)
        });
        time::advance(Duration::from_millis(10)).await;
        tokio::task::yield_now().await;

        let g2 = gate.clone();
        let small = tokio::spawn(async move {
            let permit = g2
                .acquire(8_192, Instant::now(), Duration::from_secs(10), || {
                    Duration::from_secs(60)
                })
                .await
                .unwrap();
            (Instant::now(), permit)
        });
        time::advance(Duration::from_millis(10)).await;
        tokio::task::yield_now().await;

        first.release();
        let (small_at, mut small_permit) = small.await.unwrap();
        time::advance(Duration::from_millis(50)).await;
        small_permit.release();
        let (giant_at, _giant_permit) = giant.await.unwrap();
        assert!(small_at < giant_at);
    }

    #[tokio::test(start_paused = true)]
    async fn sheds_request_when_predicted_wait_exceeds_deadline() {
        let pressure = Shared::default();
        {
            let mut state = pressure.lock().unwrap();
            // 1 MiB takes ~60s at this observed prefill rate.
            state.rates[2] = Some((std::time::Instant::now(), 60.0 / 1_048_576.0));
        }
        let gate = PrefillGate::new(1_048_576, 60, pressure);
        let now = Instant::now();
        let _first = gate
            .acquire(1_048_576, now, Duration::from_secs(10), || {
                Duration::from_secs(180)
            })
            .await
            .unwrap();
        let err = gate
            .acquire(1_048_576, now, Duration::from_secs(10), || {
                Duration::from_secs(100)
            })
            .await
            .err()
            .unwrap();
        assert!(matches!(
            err,
            super::AcquireError::Overloaded { retry_after } if retry_after >= 1
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn dropped_waiter_never_leaks_prefill_capacity() {
        let gate = PrefillGate::new(512_000, 60, Shared::default());
        let now = Instant::now();
        let mut first = gate
            .acquire(600_000, now, Duration::from_secs(10), || {
                Duration::from_secs(120)
            })
            .await
            .unwrap();
        let g1 = gate.clone();
        let cancelled = tokio::spawn(async move {
            let _ = g1
                .acquire(600_000, now, Duration::from_secs(10), || {
                    Duration::from_secs(120)
                })
                .await;
        });
        time::advance(Duration::from_millis(10)).await;
        tokio::task::yield_now().await;
        cancelled.abort();
        let _ = cancelled.await;

        first.release();
        assert_eq!(gate.active_bytes(), 0);
        let next = gate
            .acquire(600_000, Instant::now(), Duration::from_secs(10), || {
                Duration::from_secs(120)
            })
            .await;
        assert!(next.is_ok());
    }
}
#[tokio::test(start_paused = true)]
async fn cancel_after_grant() {
    let gate = PrefillGate::new(1024, 60, Shared::default());
    let request = || {
        gate.acquire(1024, time::Instant::now(), Duration::from_secs(10), || {
            Duration::from_secs(60)
        })
    };
    let first = request().await.unwrap();
    let mut next = Box::pin(request());
    assert!(
        std::future::poll_fn(|cx| std::task::Poll::Ready(std::future::Future::poll(
            next.as_mut(),
            cx
        )))
        .await
        .is_pending()
    );
    drop(first);
    drop(next);
    assert_eq!(gate.active_bytes(), 0);
}

#[tokio::test(start_paused = true)]
async fn pressure_recovery_wakes_queue_without_release() {
    let pressure = Shared::default();
    pressure
        .lock()
        .unwrap()
        .report_active_stall(1, Duration::from_secs(200));
    let gate = PrefillGate::new(1 << 20, 60, pressure.clone());
    gate.start_dispatcher();
    let acquire = || {
        gate.acquire(
            131072,
            time::Instant::now(),
            Duration::from_secs(10),
            || Duration::from_secs(60),
        )
    };
    let _first = acquire().await.unwrap();
    let mut next = Box::pin(acquire());
    assert!(
        time::timeout(Duration::from_millis(10), &mut next)
            .await
            .is_err()
    );
    pressure.lock().unwrap().clear_active_stall(1);
    assert!(
        time::timeout(Duration::from_millis(10), next)
            .await
            .unwrap()
            .is_ok()
    );
}
