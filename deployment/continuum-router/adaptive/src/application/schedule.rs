//! Async prefill admission gate backed by the domain priority scheduler.
use crate::domains::scheduler::Scheduler;
use crate::infrastructure::metrics::Shared;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tokio::sync::oneshot;
use tokio::time::{self, Duration};

struct GateState {
    scheduler: Scheduler,
    waiters: HashMap<u64, (usize, oneshot::Sender<()>)>,
}

pub struct PrefillGate {
    base_budget: usize,
    pressure: Shared,
    state: Mutex<GateState>,
}

pub struct PrefillPermit {
    gate: Arc<PrefillGate>,
    bytes: usize,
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
            pressure,
            state: Mutex::new(GateState {
                scheduler: Scheduler::new(base_budget, aging_seconds),
                waiters: HashMap::new(),
            }),
        })
    }

    pub fn active_bytes(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .scheduler
            .active_bytes()
    }

    pub fn snapshot(&self, now: Instant) -> [f64; 3] {
        let (active_bytes, queued) = {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (state.scheduler.active_bytes(), state.scheduler.queued())
        };
        let effective = self.effective_budget(now);
        [active_bytes as f64, queued as f64, effective as f64]
    }

    fn effective_budget(&self, now: Instant) -> usize {
        self.pressure
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .effective_prefill_budget(now, self.base_budget)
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
                if let Some((bytes, tx)) = state.waiters.remove(&id)
                    && tx.send(()).is_err()
                {
                    state.scheduler.release(bytes);
                    reclaimed = true;
                }
            }
            if !reclaimed {
                break;
            }
        }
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
        state.scheduler.cancel(id);
        self.drain_ready(&mut state, now);
    }

    pub async fn acquire(
        self: &Arc<Self>,
        bytes: usize,
        started: tokio::time::Instant,
        interval: Duration,
        mut deadline_fn: impl FnMut() -> Duration,
    ) -> Result<PrefillPermit, ()> {
        let bytes = bytes.max(1);
        let now = Instant::now();
        let budget = self.effective_budget(now);
        let (rx, mut guard) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.scheduler.try_acquire(bytes, budget, now) {
                return Ok(PrefillPermit {
                    gate: Arc::clone(self),
                    bytes,
                    released: false,
                });
            }
            let id = state.scheduler.enqueue(bytes, now);
            let (tx, rx) = oneshot::channel();
            state.waiters.insert(id, (bytes, tx));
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
        let mut peak = deadline_fn();
        let check = time::sleep_until(started + peak.min(interval));
        tokio::pin!(check);
        loop {
            tokio::select! {
                biased;
                result = &mut rx => {
                    guard.armed = false;
                    return match result {
                        Ok(()) => Ok(PrefillPermit {
                            gate: Arc::clone(self),
                            bytes,
                            released: false,
                        }),
                        Err(_) => Err(()),
                    };
                }
                _ = &mut check => {
                    {
                        let now = Instant::now();
                        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        self.drain_ready(&mut state, now);
                    }
                    peak = peak.max(deadline_fn());
                    let deadline = started + peak;
                    let now = tokio::time::Instant::now();
                    if now >= deadline {
                        return Err(());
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
