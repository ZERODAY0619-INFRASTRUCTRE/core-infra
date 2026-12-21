//! Prefill admission scheduler using shortest-job-first ordering with anti-starvation aging.
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
struct Waiter {
    id: u64,
    bytes: usize,
    enqueued: Instant,
}

pub struct Scheduler {
    base_budget: usize,
    aging_seconds: u64,
    active_count: usize,
    active_bytes: usize,
    next_id: u64,
    waiters: Vec<Waiter>,
}

impl Scheduler {
    pub fn new(base_budget: usize, aging_seconds: u64) -> Self {
        Self {
            base_budget,
            aging_seconds: aging_seconds.max(1),
            active_count: 0,
            active_bytes: 0,
            next_id: 0,
            waiters: Vec::new(),
        }
    }

    pub fn active_bytes(&self) -> usize {
        self.active_bytes
    }

    pub fn queued(&self) -> usize {
        self.waiters.len()
    }

    pub fn can_admit(&self, bytes: usize, effective_budget: usize) -> bool {
        if effective_budget == 0 {
            return true;
        }
        // Always admit one request when idle so oversized prompts never deadlock.
        self.active_count == 0 || self.active_bytes.saturating_add(bytes) <= effective_budget
    }

    fn effective_cost(&self, waiter: Waiter, now: Instant) -> usize {
        let elapsed = now.saturating_duration_since(waiter.enqueued).as_secs_f64();
        let credit = (elapsed / self.aging_seconds as f64) * self.base_budget as f64;
        waiter.bytes.saturating_sub(credit.max(0.0) as usize)
    }

    fn best_waiter_index(&self, now: Instant) -> Option<usize> {
        self.waiters
            .iter()
            .enumerate()
            .min_by_key(|(_, w)| (self.effective_cost(**w, now), w.enqueued, w.id))
            .map(|(idx, _)| idx)
    }

    pub fn try_acquire(&mut self, bytes: usize, effective_budget: usize, now: Instant) -> bool {
        if effective_budget == 0 {
            self.active_count += 1;
            self.active_bytes = self.active_bytes.saturating_add(bytes);
            return true;
        }
        if !self.can_admit(bytes, effective_budget) {
            return false;
        }
        if let Some(best) = self.best_waiter_index(now) {
            let head = self.waiters[best];
            if self.effective_cost(head, now) <= bytes {
                return false;
            }
        }
        self.active_count += 1;
        self.active_bytes = self.active_bytes.saturating_add(bytes);
        true
    }

    pub fn enqueue(&mut self, bytes: usize, now: Instant) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.waiters.push(Waiter {
            id,
            bytes,
            enqueued: now,
        });
        id
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        let Some(pos) = self.waiters.iter().position(|w| w.id == id) else {
            return false;
        };
        self.waiters.remove(pos);
        true
    }

    pub fn pop_ready(&mut self, effective_budget: usize, now: Instant) -> Vec<u64> {
        let mut admitted = Vec::new();
        while let Some(index) = self.best_waiter_index(now) {
            let waiter = self.waiters[index];
            if !self.can_admit(waiter.bytes, effective_budget) {
                break;
            }
            self.waiters.remove(index);
            self.active_count += 1;
            self.active_bytes = self.active_bytes.saturating_add(waiter.bytes);
            admitted.push(waiter.id);
        }
        admitted
    }

    pub fn release(&mut self, bytes: usize) {
        self.active_count = self.active_count.saturating_sub(1);
        self.active_bytes = self.active_bytes.saturating_sub(bytes);
    }
}

#[cfg(test)]
mod tests {
    use super::Scheduler;
    use std::time::{Duration, Instant};

    #[test]
    fn oversized_request_admits_when_idle_and_blocks_second_giant() {
        let now = Instant::now();
        let budget = 1_048_576;
        let mut s = Scheduler::new(budget, 60);
        assert!(s.try_acquire(1_200_000, budget, now));
        assert!(!s.try_acquire(1_200_000, budget, now));
        assert!(!s.try_acquire(16_384, budget, now));
        s.release(1_200_000);
        assert_eq!(s.active_bytes(), 0);
        assert!(s.try_acquire(16_384, budget, now));
    }

    #[test]
    fn shortest_job_jumps_ahead_until_aging_prevents_starvation() {
        let start = Instant::now();
        let budget = 1_048_576;
        let mut s = Scheduler::new(budget, 60);
        assert!(s.try_acquire(1_100_000, budget, start));
        let large = s.enqueue(1_040_000, start);
        let small = s.enqueue(16_384, start + Duration::from_secs(1));
        s.release(1_100_000);

        // Immediately after release, the small request takes priority over the fresh giant.
        assert_eq!(
            s.pop_ready(budget, start + Duration::from_secs(2)),
            vec![small]
        );
        assert!(
            !s.pop_ready(budget, start + Duration::from_secs(2))
                .contains(&large)
        );

        // After enough aging, the waiting giant holds priority ahead of a newly arrived small job.
        let late = start + Duration::from_secs(65);
        assert!(!s.try_acquire(16_384, budget, late));
        let small2 = s.enqueue(16_384, late);
        s.release(16_384);
        assert_eq!(s.pop_ready(budget, late), vec![large]);
        s.release(1_040_000);
        assert_eq!(s.pop_ready(budget, late), vec![small2]);
    }

    #[test]
    fn cancel_removes_abandoned_waiter() {
        let now = Instant::now();
        let budget = 512_000;
        let mut s = Scheduler::new(budget, 60);
        assert!(s.try_acquire(600_000, budget, now));
        let dropped = s.enqueue(600_000, now);
        let kept = s.enqueue(200_000, now);
        assert!(s.cancel(dropped));
        assert!(!s.cancel(dropped));
        s.release(600_000);
        assert_eq!(s.pop_ready(budget, now), vec![kept]);
    }
}
