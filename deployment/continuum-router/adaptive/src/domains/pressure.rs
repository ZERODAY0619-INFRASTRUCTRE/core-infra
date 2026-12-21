use crate::domains::idle::Phase;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Default)]
pub struct Sample {
    pub active: usize,
    pub ttft: Option<(u64, f64)>,
}

pub struct Pressure {
    samples: u64,
    pub misses: u64,
    pub policy: routing_policy::settings::Policy,
    last: Option<(Instant, Sample)>,
    smoothed: Option<(Instant, f64)>,
    gap_smoothed: Option<(Instant, f64)>,
}

impl Pressure {
    pub fn new(policy: routing_policy::settings::Policy) -> Self {
        Self {
            samples: 0,
            misses: 0,
            policy,
            last: None,
            smoothed: None,
            gap_smoothed: None,
        }
    }
    pub fn update(&mut self, now: Instant, sample: Sample) {
        self.samples += 1;
        let previous = self.last.replace((now, sample));
        let Some((at, old)) = previous else { return };
        let (Some((count, sum)), Some((before, total))) = (sample.ttft, old.ttft) else {
            self.smoothed = None;
            return;
        };
        // Treat process restarts and long scrape gaps as a new baseline.
        if count < before
            || sum < total
            || now.duration_since(at) > Duration::from_secs(self.policy.stale)
        {
            self.smoothed = None;
            return;
        }
        if count > before {
            let mean = (sum - total) / (count - before) as f64;
            let previous = self.recent_mean(now).unwrap_or(mean);
            self.smoothed = Some((
                now,
                self.policy.weight * mean + (1. - self.policy.weight) * previous,
            ));
        }
    }

    pub fn observe_gap(&mut self, now: Instant, gap: Duration) {
        let seconds = gap.as_secs_f64();
        if !seconds.is_finite() || seconds < 0.0 {
            return;
        }
        let previous = self.recent_gap(now).unwrap_or(seconds);
        self.gap_smoothed = Some((
            now,
            self.policy.weight * seconds + (1. - self.policy.weight) * previous,
        ));
    }

    pub fn fresh(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|(at, _)| now.duration_since(at) <= Duration::from_secs(self.policy.stale))
    }

    pub fn recent_mean(&self, now: Instant) -> Option<f64> {
        self.smoothed
            .filter(|(at, _)| now.duration_since(*at) <= Duration::from_secs(self.policy.expiry))
            .map(|(_, seconds)| seconds)
    }

    pub fn recent_gap(&self, now: Instant) -> Option<f64> {
        self.gap_smoothed
            .filter(|(at, _)| now.duration_since(*at) <= Duration::from_secs(self.policy.expiry))
            .map(|(_, seconds)| seconds)
    }

    fn penalty(&self, seconds: Option<f64>) -> u64 {
        seconds.map_or(0, |v| {
            (v - self.policy.grace as f64)
                .clamp(0.0, self.policy.delay_limit as f64)
                .ceil() as u64
        })
    }

    pub fn snapshot(&self, now: Instant) -> [f64; 9] {
        let fresh = self.fresh(now);
        let age = self
            .last
            .map_or(f64::NAN, |(at, _)| now.duration_since(at).as_secs_f64());
        let active = self
            .last
            .filter(|_| fresh)
            .map_or(f64::NAN, |(_, s)| s.active as f64);
        let ttft = self.recent_mean(now).filter(|_| fresh).unwrap_or(f64::NAN);
        let gap = self.recent_gap(now).unwrap_or(f64::NAN);
        let gap_penalty = self.penalty(self.recent_gap(now)) as f64;
        [
            u8::from(fresh) as f64,
            age,
            active,
            ttft,
            self.estimate(now).1 as f64,
            self.samples as f64,
            self.misses as f64,
            gap,
            gap_penalty,
        ]
    }

    pub fn estimate(&self, now: Instant) -> (usize, u64) {
        let Some((_, sample)) = self
            .last
            .filter(|(at, _)| now.duration_since(*at) <= Duration::from_secs(self.policy.stale))
        else {
            return (0, 0);
        };
        // TTFT is a prefill signal, not a measurement of inter-token gaps.
        let extra = self.penalty(self.recent_mean(now));
        (sample.active.saturating_sub(1), extra)
    }

    pub fn delay_for(&self, now: Instant, phase: Phase) -> (usize, u64) {
        let (peers, ttft_extra) = self.estimate(now);
        match phase {
            Phase::FirstByte => (peers, ttft_extra),
            Phase::ChunkInterval => {
                // Combine observed inter-chunk gap EWMA with router TTFT pressure.
                let gap_extra = self.penalty(self.recent_gap(now));
                (peers, ttft_extra.max(gap_extra))
            }
        }
    }

    pub fn effective_prefill_budget(&self, now: Instant, base_budget: usize) -> usize {
        if base_budget == 0 {
            return 0;
        }
        let (_, ttft_extra) = self.estimate(now);
        if ttft_extra == 0 || self.policy.delay_limit == 0 {
            return base_budget;
        }
        // Tighten concurrent prefill admission toward one step under sustained TTFT pressure.
        let floor = base_budget.min(self.policy.step_bytes);
        let ratio = (ttft_extra as f64 / self.policy.delay_limit as f64).clamp(0.0, 1.0);
        let span = (base_budget - floor) as f64;
        floor + ((1.0 - ratio) * span).round() as usize
    }
}

#[test]
fn cumulative_samples_expire_and_reset() {
    let start = Instant::now();
    let mut p = Pressure::default();
    let sample = |count, sum| Sample {
        active: 4,
        ttft: Some((count, sum)),
    };
    p.update(start, sample(100, 900.));
    assert_eq!(p.estimate(start), (3, 0));
    p.update(start, sample(102, 960.));
    assert_eq!(p.estimate(start), (3, 25));
    assert_eq!(p.estimate(start + Duration::from_secs(31)), (0, 0));
    p.update(start + Duration::from_secs(32), sample(1, 5.));
    assert_eq!(p.estimate(start + Duration::from_secs(32)), (3, 0));
}

#[test]
fn gap_ewma_and_dynamic_prefill_budget_respond_to_pressure() {
    let start = Instant::now();
    let mut p = Pressure::default();
    p.observe_gap(start, Duration::from_secs(20));
    assert_eq!(p.delay_for(start, Phase::FirstByte), (0, 0));
    assert_eq!(p.delay_for(start, Phase::ChunkInterval), (0, 15));
    assert_eq!(p.effective_prefill_budget(start, 1_048_576), 1_048_576);
    p.update(
        start,
        Sample {
            active: 2,
            ttft: Some((1, 5.)),
        },
    );
    p.update(
        start + Duration::from_secs(10),
        Sample {
            active: 2,
            ttft: Some((2, 55.)),
        },
    );
    assert_eq!(
        p.effective_prefill_budget(start + Duration::from_secs(10), 1_048_576),
        131_072
    );
}

#[cfg(test)]
impl Default for Pressure {
    fn default() -> Self {
        Self::new(crate::test_policy())
    }
}
