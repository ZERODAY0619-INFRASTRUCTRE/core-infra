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
}

impl Pressure {
    pub fn new(policy: routing_policy::settings::Policy) -> Self {
        Self {
            samples: 0,
            misses: 0,
            policy,
            last: None,
            smoothed: None,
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

    pub fn fresh(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|(at, _)| now.duration_since(at) <= Duration::from_secs(self.policy.stale))
    }

    pub fn recent_mean(&self, now: Instant) -> Option<f64> {
        self.smoothed
            .filter(|(at, _)| now.duration_since(*at) <= Duration::from_secs(self.policy.expiry))
            .map(|(_, seconds)| seconds)
    }

    pub fn snapshot(&self, now: Instant) -> [f64; 7] {
        let fresh = self.fresh(now);
        let age = self
            .last
            .map_or(f64::NAN, |(at, _)| now.duration_since(at).as_secs_f64());
        let active = self
            .last
            .filter(|_| fresh)
            .map_or(f64::NAN, |(_, s)| s.active as f64);
        let ttft = self.recent_mean(now).filter(|_| fresh).unwrap_or(f64::NAN);
        [
            u8::from(fresh) as f64,
            age,
            active,
            ttft,
            self.estimate(now).1 as f64,
            self.samples as f64,
            self.misses as f64,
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
        let extra = self.recent_mean(now).map_or(0, |v| {
            (v - self.policy.grace as f64)
                .clamp(0.0, self.policy.delay_limit as f64)
                .ceil() as u64
        });
        (sample.active.saturating_sub(1), extra)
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

#[cfg(test)]
impl Default for Pressure {
    fn default() -> Self {
        Self::new(crate::test_policy())
    }
}
