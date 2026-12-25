//! Bound every series by configured route and fixed enum values.
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

pub const TIME_MS: &[u64] = &[
    1, 5, 10, 25, 50, 100, 250, 500, 1000, 2000, 5000, 10000, 15000, 30000, 45000, 60000, 75000,
    90000, 120000, 150000, 180000, 300000, 600000,
];
pub const SIZES: &[u64] = &[
    1024, 4096, 16384, 65536, 131072, 262144, 524288, 1048576, 2097152, 4194304, 8388608, 10485760,
];
pub const BUDGET: &[u64] = &[
    15, 30, 60, 75, 90, 105, 120, 135, 150, 165, 180, 210, 240, 270, 300,
];

pub struct Histogram {
    pub bounds: &'static [u64],
    pub bins: Vec<AtomicU64>,
    pub sum: AtomicU64,
}

impl Histogram {
    fn new(bounds: &'static [u64]) -> Self {
        Self {
            bounds,
            bins: (0..=bounds.len()).map(|_| AtomicU64::default()).collect(),
            sum: AtomicU64::default(),
        }
    }
    pub fn record(&self, value: u64) {
        let index = self.bounds.partition_point(|limit| *limit < value);
        self.sum.fetch_add(value, Ordering::Relaxed);
        self.bins[index].fetch_add(1, Ordering::Relaxed);
    }
    pub fn elapsed(&self, duration: Duration) {
        self.record(duration.as_millis().min(u128::from(u64::MAX)) as u64);
    }
}

pub const OUTCOMES: [&str; 6] = [
    "done",
    "eof_without_done",
    "first_data_timeout",
    "gap_timeout",
    "read_error",
    "dropped",
];
pub const CLASSES: [&str; 6] = ["2xx", "3xx", "4xx", "429", "5xx", "other"];
pub const ERRORS_5XX: [&str; 5] = ["500", "502", "503", "504", "other"];
pub const COMPONENTS: [&str; 4] = ["base", "input", "peers", "ttft"];

pub struct Counters {
    pub active: AtomicUsize,
    pub requests: AtomicU64,
    pub streaming: AtomicU64,
    pub outcomes: [AtomicU64; OUTCOMES.len()],
    pub response_timeouts: AtomicU64,
    pub prefill_queue_timeouts: AtomicU64,
    pub prefill_shed: AtomicU64,
    pub prefix_hits: AtomicU64,
    pub gateway_errors: AtomicU64,
    pub statuses: [AtomicU64; CLASSES.len()],
    pub errors_5xx: [AtomicU64; ERRORS_5XX.len()],
    pub components: [AtomicU64; COMPONENTS.len()],
    pub capped: AtomicU64,
    pub fallback: AtomicU64,
    pub response_bytes: AtomicU64,
    pub data_frames: AtomicU64,
    pub preamble_bytes: AtomicU64,
    pub input: Histogram,
    pub budget: Histogram,
    pub chunk_budget: Histogram,
    pub prefill_queue: Histogram,
    pub headers: Histogram,
    pub first: Histogram,
    pub gaps: Histogram,
    pub duration: Histogram,
    pub longest_gap: Histogram,
    pub idle_on_timeout: Histogram,
}

impl Default for Counters {
    fn default() -> Self {
        Self {
            active: AtomicUsize::new(0),
            requests: AtomicU64::new(0),
            streaming: AtomicU64::new(0),
            outcomes: Default::default(),
            response_timeouts: AtomicU64::new(0),
            prefill_queue_timeouts: AtomicU64::new(0),
            prefill_shed: AtomicU64::new(0),
            prefix_hits: AtomicU64::new(0),
            gateway_errors: AtomicU64::new(0),
            statuses: Default::default(),
            errors_5xx: Default::default(),
            components: Default::default(),
            capped: AtomicU64::new(0),
            fallback: AtomicU64::new(0),
            response_bytes: AtomicU64::new(0),
            data_frames: AtomicU64::new(0),
            preamble_bytes: AtomicU64::new(0),
            input: Histogram::new(SIZES),
            budget: Histogram::new(BUDGET),
            chunk_budget: Histogram::new(BUDGET),
            prefill_queue: Histogram::new(TIME_MS),
            headers: Histogram::new(TIME_MS),
            first: Histogram::new(TIME_MS),
            gaps: Histogram::new(TIME_MS),
            duration: Histogram::new(TIME_MS),
            longest_gap: Histogram::new(TIME_MS),
            idle_on_timeout: Histogram::new(TIME_MS),
        }
    }
}
impl Counters {
    pub fn status(&self, code: u16) {
        let index = match code {
            200..=299 => 0,
            300..=399 => 1,
            429 => 3,
            400..=499 => 2,
            500..=599 => 4,
            _ => 5,
        };
        self.statuses[index].fetch_add(1, Ordering::Relaxed);
        if (500..=599).contains(&code) {
            let err_idx = match code {
                500 => 0,
                502 => 1,
                503 => 2,
                504 => 3,
                _ => 4,
            };
            self.errors_5xx[err_idx].fetch_add(1, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Counters;
    use std::sync::atomic::Ordering;

    #[test]
    fn status_breaks_down_upstream_5xx_codes() {
        let c = Counters::default();
        for code in [500, 502, 503, 504, 524, 200] {
            c.status(code);
        }
        assert_eq!(c.statuses[0].load(Ordering::Relaxed), 1);
        assert_eq!(c.statuses[4].load(Ordering::Relaxed), 5);
        assert_eq!(c.errors_5xx[0].load(Ordering::Relaxed), 1);
        assert_eq!(c.errors_5xx[1].load(Ordering::Relaxed), 1);
        assert_eq!(c.errors_5xx[2].load(Ordering::Relaxed), 1);
        assert_eq!(c.errors_5xx[3].load(Ordering::Relaxed), 1);
        assert_eq!(c.errors_5xx[4].load(Ordering::Relaxed), 1);
    }
}
