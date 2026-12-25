//! Prefill admission scheduler using client-isolated DRR + SJF ordering with anti-starvation aging.
use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone, Copy)]
struct Waiter {
    id: u64,
    client_key: u64,
    bytes: usize,
    cost: usize,
    bypasses: u8,
    enqueued: Instant,
}

pub struct Scheduler {
    base_budget: usize,
    aging_seconds: u64,
    active_count: usize,
    active_bytes: usize,
    next_id: u64,
    waiters: Vec<Waiter>,
    deficits: HashMap<u64, usize>,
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
            deficits: HashMap::new(),
        }
    }

    pub fn active_bytes(&self) -> usize {
        self.active_bytes
    }

    pub fn queued(&self) -> usize {
        self.waiters.len()
    }

    pub fn drr_clients(&self) -> usize {
        self.deficits.len()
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
        waiter.cost.saturating_sub(credit.max(0.0) as usize)
    }

    pub fn try_acquire(&mut self, bytes: usize, effective_budget: usize, _now: Instant) -> bool {
        if effective_budget == 0 {
            self.active_count += 1;
            self.active_bytes = self.active_bytes.saturating_add(bytes);
            return true;
        }
        if !self.can_admit(bytes, effective_budget) {
            return false;
        }
        if !self.waiters.is_empty() {
            return false;
        }
        self.active_count += 1;
        self.active_bytes = self.active_bytes.saturating_add(bytes);
        true
    }

    #[cfg(test)]
    pub fn enqueue(&mut self, bytes: usize, now: Instant) -> u64 {
        self.enqueue_cost(bytes, bytes, now)
    }
    #[cfg(test)]
    pub fn enqueue_cost(&mut self, bytes: usize, cost: usize, now: Instant) -> u64 {
        self.enqueue_for_client(0, bytes, cost, now)
    }

    pub fn enqueue_for_client(
        &mut self,
        client_key: u64,
        bytes: usize,
        cost: usize,
        now: Instant,
    ) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.waiters.push(Waiter {
            id,
            client_key,
            bytes,
            cost,
            bypasses: 0,
            enqueued: now,
        });
        self.deficits.entry(client_key).or_insert(0);
        id
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        let Some(pos) = self.waiters.iter().position(|w| w.id == id) else {
            return false;
        };
        self.waiters.swap_remove(pos);
        true
    }

    pub fn pop_ready(&mut self, effective_budget: usize, now: Instant) -> Vec<u64> {
        let mut admitted = Vec::new();
        let mut queue = std::mem::take(&mut self.waiters);
        let quantum = self.base_budget.clamp(1, 131_072);
        let max_deficit = quantum.saturating_mul(4);
        let multi_client = self.deficits.len() > 1;
        let can_admit_any = queue
            .iter()
            .any(|w| self.can_admit(w.bytes, effective_budget));
        if multi_client && can_admit_any {
            for entry in self.deficits.values_mut() {
                *entry = entry.saturating_add(quantum).min(max_deficit);
            }
        }
        queue.sort_unstable_by_key(|w| {
            let aged = now.saturating_duration_since(w.enqueued).as_secs() >= self.aging_seconds;
            let eff_cost = if aged {
                0
            } else {
                self.effective_cost(*w, now)
            };
            let deficit_rank = if multi_client {
                let credit = self.deficits.get(&w.client_key).copied().unwrap_or(0);
                eff_cost.saturating_sub(credit)
            } else {
                eff_cost
            };
            (!aged, deficit_rank, eff_cost, w.enqueued, w.id)
        });
        let mut blocked: Option<usize> = None;
        let mut kept = 0;
        for index in 0..queue.len() {
            let waiter = queue[index];
            if let Some(head) = blocked
                && (queue[head].bypasses >= 3
                    || now
                        .saturating_duration_since(queue[head].enqueued)
                        .as_secs()
                        >= self.aging_seconds)
            {
                queue[kept] = waiter;
                kept += 1;
                continue;
            }
            if !self.can_admit(waiter.bytes, effective_budget) {
                blocked.get_or_insert(kept);
                queue[kept] = waiter;
                kept += 1;
                continue;
            }
            if let Some(head) = blocked {
                queue[head].bypasses += 1;
            }
            if multi_client && let Some(credit) = self.deficits.get_mut(&waiter.client_key) {
                *credit = credit.saturating_sub(waiter.cost);
            }
            self.active_count += 1;
            self.active_bytes = self.active_bytes.saturating_add(waiter.bytes);
            admitted.push(waiter.id);
        }
        queue.truncate(kept);
        self.waiters = queue;
        if self.waiters.is_empty() {
            self.deficits.clear();
        } else if multi_client && !admitted.is_empty() {
            self.deficits
                .retain(|k, _| self.waiters.iter().any(|w| w.client_key == *k));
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

    #[test]
    fn drr_deficit_does_not_accumulate_while_stalled() {
        let now = Instant::now();
        let budget = 1024;
        let mut s = Scheduler::new(budget, 60);
        assert!(s.try_acquire(1024, budget, now));
        s.enqueue_for_client(1, 512, 512, now);
        s.enqueue_for_client(2, 512, 512, now);
        for _ in 0..20 {
            assert!(s.pop_ready(budget, now).is_empty());
        }
        assert!(s.deficits.values().all(|&d| d == 0));
    }
}
#[test]
fn bounded_backfill() {
    let now = Instant::now();
    let mut s = Scheduler::new(1024, 60);
    assert!(s.try_acquire(768, 1024, now));
    s.enqueue(512, now);
    let later = now + std::time::Duration::from_secs(31);
    let small = s.enqueue(32, later);
    assert_eq!(s.pop_ready(1024, later), vec![small]);
    for _ in 0..4 {
        s.enqueue(32, later);
    }
    assert_eq!(s.pop_ready(1024, later).len(), 2);
    assert!(s.pop_ready(1024, later).is_empty());
}

#[test]
fn cheaper_large_prompt_wins_but_reserves_actual_bytes() {
    let now = Instant::now();
    let mut s = Scheduler::new(1024, 60);
    s.enqueue_cost(320, 320, now);
    let cached = s.enqueue_cost(800, 50, now);
    assert_eq!(s.pop_ready(1024, now), vec![cached]);
    assert_eq!(s.active_bytes(), 800);
}
