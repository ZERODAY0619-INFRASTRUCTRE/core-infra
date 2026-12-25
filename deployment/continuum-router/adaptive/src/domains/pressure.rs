use crate::domains::idle::Phase;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

// Multiplier on mean absolute deviation for dynamic local-model latency spread.
const VARIANCE_MULTIPLIER: f64 = 2.0;
const GRADIENT_SHORT_ALPHA: f64 = 0.25;
const GRADIENT_LONG_ALPHA: f64 = 0.05;
const GRADIENT_WARMUP_SAMPLES: u64 = 4;
const GRADIENT_NOISE_FLOOR_SECONDS: f64 = 0.5;
const GRADIENT_TRIGGER: f64 = 0.85;
const GRADIENT_MIN: f64 = 0.5;
const GAP_TARGET_SECONDS: f64 = 2.0;

// Tracks short-term vs long-term inter-chunk gap ratio (Gradient2) for proactive congestion control.
#[derive(Clone, Copy)]
struct GapGradient {
    updated: Instant,
    short_ema: f64,
    long_ema: f64,
    samples: u64,
}

impl GapGradient {
    fn new(now: Instant, sample: f64) -> Self {
        Self {
            updated: now,
            short_ema: sample,
            long_ema: sample,
            samples: 1,
        }
    }

    fn fresh(&self, now: Instant, expiry_seconds: u64) -> bool {
        now.saturating_duration_since(self.updated) <= Duration::from_secs(expiry_seconds)
    }

    fn record(&mut self, now: Instant, sample: f64, expiry_seconds: u64) -> f64 {
        if !self.fresh(now, expiry_seconds) {
            *self = Self::new(now, sample);
            return 1.0;
        }
        self.short_ema =
            GRADIENT_SHORT_ALPHA * sample + (1.0 - GRADIENT_SHORT_ALPHA) * self.short_ema;
        self.long_ema = GRADIENT_LONG_ALPHA * sample + (1.0 - GRADIENT_LONG_ALPHA) * self.long_ema;
        self.samples = self.samples.saturating_add(1);
        self.updated = now;
        self.ratio()
    }

    fn ratio(self) -> f64 {
        if self.samples < GRADIENT_WARMUP_SAMPLES
            || self.short_ema <= GRADIENT_NOISE_FLOOR_SECONDS
            || self.long_ema <= 0.0
        {
            return 1.0;
        }
        (self.long_ema / self.short_ema).clamp(GRADIENT_MIN, 1.0)
    }
}

#[derive(Clone, Copy, Default)]
pub struct Sample {
    pub active: usize,
    pub ttft: Option<(u64, f64)>,
}

// Tracks recent latency with EWMA, mean absolute deviation, and a decaying tail peak.
#[derive(Clone, Copy)]
struct LatencyTracker {
    updated: Instant,
    ewma: f64,
    mad: f64,
    peak: f64,
    peak_at: Instant,
}

impl LatencyTracker {
    fn new(now: Instant, sample: f64) -> Self {
        Self {
            updated: now,
            ewma: sample,
            mad: 0.0,
            peak: sample,
            peak_at: now,
        }
    }

    fn fresh(&self, now: Instant, expiry_seconds: u64) -> bool {
        now.saturating_duration_since(self.updated) <= Duration::from_secs(expiry_seconds)
    }

    fn decayed_peak(&self, now: Instant, expiry_seconds: u64) -> f64 {
        let horizon = expiry_seconds.max(1) as f64;
        let age = now.saturating_duration_since(self.peak_at).as_secs_f64();
        let decay = (1.0 - age / horizon).clamp(0.0, 1.0);
        self.ewma + (self.peak - self.ewma).max(0.0) * decay
    }

    fn effective(&self, now: Instant, expiry_seconds: u64) -> f64 {
        let spread = self.ewma + VARIANCE_MULTIPLIER * self.mad;
        spread.max(self.decayed_peak(now, expiry_seconds))
    }

    fn record(&mut self, now: Instant, sample: f64, weight: f64, expiry_seconds: u64) {
        if !self.fresh(now, expiry_seconds) {
            *self = Self::new(now, sample);
            return;
        }
        let prev_ewma = self.ewma;
        let prev_peak = self.decayed_peak(now, expiry_seconds);
        let dev = (sample - prev_ewma).abs();
        self.ewma = weight * sample + (1.0 - weight) * prev_ewma;
        self.mad = weight * dev + (1.0 - weight) * self.mad;
        self.updated = now;
        if sample >= prev_peak {
            self.peak = sample;
            self.peak_at = now;
        }
    }

    // Raises only the tail peak envelope when a real multi-second pause completes mid-stream.
    fn record_peak(&mut self, now: Instant, sample: f64, expiry_seconds: u64) {
        if !self.fresh(now, expiry_seconds) {
            *self = Self::new(now, sample);
            return;
        }
        let current_peak = self.decayed_peak(now, expiry_seconds);
        self.updated = now;
        if sample >= current_peak {
            self.peak = sample;
            self.peak_at = now;
        }
    }
}

pub struct Pressure {
    pub changed: std::sync::Arc<tokio::sync::Notify>,
    local: std::collections::VecDeque<(Instant, usize, f64)>,
    // Each optional estimate represents uncached prefill seconds per request byte.
    pub rates: [Option<(Instant, f64)>; 3],
    reduction: Option<(Instant, f64)>,
    samples: u64,
    pub misses: u64,
    pub policy: routing_policy::settings::Policy,
    last: Option<(Instant, Sample)>,
    ttft: Option<LatencyTracker>,
    gap: Option<LatencyTracker>,
    gap_gradient: Option<GapGradient>,
    active_streams: usize,
    // Live silent durations of active decoding streams, used only to tighten prefill admission.
    active_stalls: BTreeMap<u64, Duration>,
}

impl Pressure {
    pub fn new(policy: routing_policy::settings::Policy) -> Self {
        Self {
            changed: Default::default(),
            local: Default::default(),
            rates: [None; 3],
            reduction: None,
            samples: 0,
            misses: 0,
            policy,
            last: None,
            ttft: None,
            gap: None,
            gap_gradient: None,
            active_streams: 0,
            active_stalls: BTreeMap::new(),
        }
    }

    fn bucket(&self, bytes: usize) -> usize {
        let step = self.policy.step_bytes;
        usize::from(bytes > step) + usize::from(bytes > step.saturating_mul(4))
    }
    pub fn estimate_seconds(&self, now: Instant, bytes: usize) -> Option<f64> {
        let bucket = self.bucket(bytes);
        self.rates[bucket]
            .filter(|(at, _)| now.saturating_duration_since(*at).as_secs() < self.policy.stale)
            .map(|(_, seconds_per_byte)| seconds_per_byte * bytes as f64)
            .or_else(|| self.quantiles(now, Some(bucket)).map(|q| q[0]))
    }

    pub fn cost(&self, now: Instant, bytes: usize) -> usize {
        self.estimate_seconds(now, bytes).map_or(bytes, |secs| {
            ((secs * self.policy.step_bytes as f64 / self.policy.grace.max(1) as f64) as usize)
                .max(1)
        })
    }
    fn quantiles(&self, now: Instant, bucket: Option<usize>) -> Option<[f64; 3]> {
        let mut values: Vec<_> = self
            .local
            .iter()
            .filter(|(at, b, _)| {
                bucket.is_none_or(|wanted| wanted == *b)
                    && now.saturating_duration_since(*at) <= Duration::from_secs(self.policy.expiry)
            })
            .map(|v| v.2)
            .collect();
        if values.is_empty() || (bucket.is_some() && values.len() < 4) {
            return None;
        }
        values.sort_unstable_by(f64::total_cmp);
        Some([50, 90, 95].map(|pct| values[(values.len() * pct).div_ceil(100) - 1]))
    }
    pub fn observe_first(&mut self, now: Instant, bytes: usize, seconds: f64) {
        if self.local.len() == 128 {
            self.local.pop_front();
        }
        self.local.push_back((now, self.bucket(bytes), seconds));
        self.feedback(now, seconds, false);
    }
    pub fn first_delay(&self, now: Instant, bytes: usize) -> (usize, u64) {
        let (peers, extra) = self.estimate(now);
        let q = self
            .quantiles(now, Some(self.bucket(bytes)))
            .or_else(|| self.quantiles(now, None));
        (
            peers,
            extra.max(self.penalty(q.map(|v| v[2]), self.policy.delay_limit)),
        )
    }
    fn recovered(&self, now: Instant) -> f64 {
        self.reduction.map_or(1., |(at, fraction)| {
            let periods = now.saturating_duration_since(at).as_secs() / self.policy.interval.max(1);
            (fraction + periods as f64 / 16.).min(1.)
        })
    }
    pub fn timeout(&mut self, now: Instant) {
        self.reduction = Some((now, 0.));
        self.changed.notify_one();
    }
    fn feedback(&mut self, now: Instant, seconds: f64, decode: bool) {
        if seconds <= self.policy.grace as f64 {
            return;
        }
        let limit = if decode {
            self.policy.gap_delay_limit
        } else {
            self.policy.delay_limit
        };
        if limit == 0 {
            return;
        }
        let cap = 1. - self.penalty(Some(seconds), limit) as f64 / limit as f64;
        let factor = if decode { 0.5 } else { 0.75 };
        let next = self.recovered(now) * factor;
        self.reduction = Some((now, next.min(cap)));
        self.changed.notify_one();
    }
    pub fn update(&mut self, now: Instant, sample: Sample) {
        self.samples += 1;
        let previous = self.last.replace((now, sample));
        let Some((at, old)) = previous else { return };
        let (Some((count, sum)), Some((before, total))) = (sample.ttft, old.ttft) else {
            self.ttft = None;
            return;
        };
        // Treat process restarts and long scrape gaps as a new baseline.
        if count < before
            || sum < total
            || now.duration_since(at) > Duration::from_secs(self.policy.stale)
        {
            self.ttft = None;
            return;
        }
        if count > before {
            let mean = (sum - total) / (count - before) as f64;
            if !mean.is_finite() || mean < 0.0 {
                return;
            }
            if self.quantiles(now, None).is_none() {
                self.feedback(now, mean, false);
            }
            match &mut self.ttft {
                Some(tracker) => {
                    tracker.record(now, mean, self.policy.weight, self.policy.expiry);
                }
                None => {
                    self.ttft = Some(LatencyTracker::new(now, mean));
                }
            }
        }
    }

    // Records a stream-level maximum inter-chunk gap without token-level dilution.
    pub fn observe_gap(&mut self, now: Instant, gap: Duration) {
        let seconds = gap.as_secs_f64();
        if !seconds.is_finite() || seconds < 0.0 {
            return;
        }
        let gradient = match &mut self.gap_gradient {
            Some(tracker) => tracker.record(now, seconds, self.policy.gap_expiry),
            None => {
                self.gap_gradient = Some(GapGradient::new(now, seconds));
                1.0
            }
        };
        if gradient < GRADIENT_TRIGGER {
            let next = (self.recovered(now) * gradient).clamp(0.0, 1.0);
            self.reduction = Some((now, next));
            self.changed.notify_one();
        }
        match &mut self.gap {
            Some(tracker) => {
                tracker.record(now, seconds, self.policy.weight, self.policy.gap_expiry);
            }
            None => {
                self.gap = Some(LatencyTracker::new(now, seconds));
            }
        }
    }

    pub fn gap_gradient(&self, now: Instant) -> f64 {
        self.gap_gradient
            .filter(|g| g.fresh(now, self.policy.gap_expiry))
            .map_or(1.0, GapGradient::ratio)
    }

    pub fn stream_started(&mut self) {
        self.active_streams = self.active_streams.saturating_add(1);
    }

    pub fn stream_ended(&mut self) {
        self.active_streams = self.active_streams.saturating_sub(1);
        self.changed.notify_one();
    }

    pub fn tbt_pressure(&self, now: Instant) -> f64 {
        if self.active_streams == 0 {
            return 0.0;
        }
        let Some(short_gap) = self
            .gap_gradient
            .filter(|g| g.fresh(now, self.policy.gap_expiry))
            .map(|g| g.short_ema)
        else {
            return 0.0;
        };
        let stream_factor =
            (self.active_streams as f64 / self.policy.peer_limit.max(1) as f64).min(1.0);
        let gap_factor = (short_gap / GAP_TARGET_SECONDS).clamp(0.0, 1.0);
        stream_factor * gap_factor
    }

    // Raises the decaying tail envelope when a long inter-chunk pause completes mid-stream.
    pub fn observe_gap_peak(&mut self, now: Instant, gap: Duration) {
        self.feedback(now, gap.as_secs_f64(), true);
        let seconds = gap.as_secs_f64();
        if !seconds.is_finite() || seconds < 0.0 {
            return;
        }
        match &mut self.gap {
            Some(tracker) => {
                tracker.record_peak(now, seconds, self.policy.gap_expiry);
            }
            None => {
                self.gap = Some(LatencyTracker::new(now, seconds));
            }
        }
    }

    pub fn report_active_stall(&mut self, stream_id: u64, elapsed: Duration) {
        self.active_stalls.insert(stream_id, elapsed);
    }

    pub fn clear_active_stall(&mut self, stream_id: u64) {
        if self.active_stalls.remove(&stream_id).is_some() {
            self.changed.notify_one();
        }
    }

    pub fn max_active_stall(&self) -> Duration {
        self.active_stalls
            .values()
            .copied()
            .max()
            .unwrap_or(Duration::ZERO)
    }

    pub fn fresh(&self, now: Instant) -> bool {
        self.last
            .is_some_and(|(at, _)| now.duration_since(at) <= Duration::from_secs(self.policy.stale))
    }

    fn active_ttft(&self, now: Instant) -> Option<LatencyTracker> {
        self.ttft.filter(|t| t.fresh(now, self.policy.expiry))
    }

    fn active_gap(&self, now: Instant) -> Option<LatencyTracker> {
        self.gap.filter(|t| t.fresh(now, self.policy.gap_expiry))
    }

    fn effective_ttft(&self, now: Instant) -> Option<f64> {
        self.active_ttft(now)
            .map(|t| t.effective(now, self.policy.expiry))
    }

    fn effective_gap(&self, now: Instant) -> Option<f64> {
        self.active_gap(now)
            .map(|t| t.effective(now, self.policy.gap_expiry))
    }

    fn penalty(&self, seconds: Option<f64>, limit: u64) -> u64 {
        seconds.map_or(0, |v| {
            (v - self.policy.grace as f64)
                .clamp(0.0, limit as f64)
                .ceil() as u64
        })
    }

    pub fn snapshot(&self, now: Instant) -> [f64; 18] {
        let [p50, p90, p95] = self.quantiles(now, None).unwrap_or([f64::NAN; 3]);
        let fresh = self.fresh(now);
        let age = self
            .last
            .map_or(f64::NAN, |(at, _)| now.duration_since(at).as_secs_f64());
        let active = self
            .last
            .filter(|_| fresh)
            .map_or(f64::NAN, |(_, s)| s.active as f64);
        let ttft_tracker = self.active_ttft(now).filter(|_| fresh);
        let ttft = ttft_tracker.map_or(f64::NAN, |t| t.ewma);
        let ttft_mad = ttft_tracker.map_or(f64::NAN, |t| t.mad);
        let gap_tracker = self.active_gap(now);
        let gap = gap_tracker.map_or(f64::NAN, |t| t.ewma);
        let gap_mad = gap_tracker.map_or(f64::NAN, |t| t.mad);
        let gap_peak =
            gap_tracker.map_or(f64::NAN, |t| t.decayed_peak(now, self.policy.gap_expiry));
        let gap_penalty = self.penalty(self.effective_gap(now), self.policy.gap_delay_limit) as f64;
        let active_stall = self.max_active_stall().as_secs_f64();
        let gap_gradient = self.gap_gradient(now);
        let tbt_pressure = self.tbt_pressure(now);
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
            ttft_mad,
            gap_mad,
            gap_peak,
            active_stall,
            p50,
            p90,
            p95,
            gap_gradient,
            tbt_pressure,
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
        let extra = self.penalty(self.effective_ttft(now), self.policy.delay_limit);
        (sample.active.saturating_sub(1), extra)
    }

    pub fn delay_for(&self, now: Instant, phase: Phase) -> (usize, u64) {
        let (peers, ttft_extra) = self.estimate(now);
        match phase {
            Phase::FirstByte => (peers, ttft_extra),
            Phase::ChunkInterval => {
                // Combine observed per-stream tail gap pressure with router TTFT pressure.
                // Never include active_stalls here so a silent stream cannot self-extend its timeout.
                let gap_extra = self.penalty(self.effective_gap(now), self.policy.gap_delay_limit);
                (peers, ttft_extra.max(gap_extra))
            }
        }
    }

    pub fn effective_prefill_budget(&self, now: Instant, base_budget: usize) -> usize {
        if base_budget == 0 {
            return 0;
        }
        let stall_secs = self.max_active_stall().as_secs_f64();
        let stall_extra = if stall_secs > 0.0 {
            self.penalty(Some(stall_secs), self.policy.gap_delay_limit)
        } else {
            0
        };
        let decode_ratio = if self.policy.gap_delay_limit > 0 {
            stall_extra as f64 / self.policy.gap_delay_limit as f64
        } else {
            0.0
        };
        let ratio = (1. - self.recovered(now))
            .max(decode_ratio)
            .max(self.tbt_pressure(now))
            .clamp(0.0, 1.0);
        if ratio <= 0.0 {
            return base_budget;
        }
        // Tighten concurrent prefill admission toward one step under TTFT or decode stall pressure.
        let floor = base_budget.min(self.policy.step_bytes);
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
fn gap_gradient_tightens_prefill_proactively_before_stall() {
    let start = Instant::now();
    let mut p = Pressure::default();
    // Establish a healthy baseline around 0.2s inter-chunk gaps.
    for i in 0..6 {
        p.observe_gap(start + Duration::from_secs(i), Duration::from_millis(200));
    }
    assert_eq!(
        p.effective_prefill_budget(start + Duration::from_secs(6), 2_097_152),
        2_097_152
    );
    // Rising gaps (1.5s, still well below grace=5s) trigger proactive Gradient2 tightening.
    for i in 6..10 {
        p.observe_gap(start + Duration::from_secs(i), Duration::from_millis(1500));
    }
    let now = start + Duration::from_secs(10);
    assert!(p.gap_gradient(now) < GRADIENT_TRIGGER);
    let tightened = p.effective_prefill_budget(now, 2_097_152);
    assert!(
        tightened < 2_097_152,
        "expected proactive tightening, got {tightened}"
    );
    // Budget recovers over time once gaps stabilize.
    let later = now + Duration::from_secs(200);
    assert!(p.effective_prefill_budget(later, 2_097_152) > tightened);
}

#[test]
fn tbt_pressure_scales_with_active_streams_and_short_gap() {
    let start = Instant::now();
    let mut p = Pressure::default();
    assert_eq!(p.tbt_pressure(start), 0.0);
    p.stream_started();
    p.stream_started();
    p.stream_started();
    for i in 0..5 {
        p.observe_gap(start + Duration::from_secs(i), Duration::from_secs(2));
    }
    let pressure = p.tbt_pressure(start + Duration::from_secs(5));
    assert!(pressure > 0.0 && pressure <= 1.0);
    p.stream_ended();
    p.stream_ended();
    p.stream_ended();
    assert_eq!(p.tbt_pressure(start + Duration::from_secs(5)), 0.0);
}

#[test]
fn gap_ewma_and_dynamic_prefill_budget_respond_to_pressure() {
    let start = Instant::now();
    let mut p = Pressure::default();
    p.observe_gap_peak(start, Duration::from_secs(20));
    p.observe_gap(start, Duration::from_secs(20));
    assert_eq!(p.delay_for(start, Phase::FirstByte), (0, 0));
    assert_eq!(p.delay_for(start, Phase::ChunkInterval), (0, 15));
    let after_gap = p.effective_prefill_budget(start, 1_048_576);
    assert!(after_gap < 1_048_576 && after_gap > 131_072);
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

#[test]
fn volatile_local_latency_retains_variance_headroom_and_tightens_prefill_on_decode_gaps() {
    let start = Instant::now();
    let mut p = Pressure::default();
    // Bimodal local TTFT: fast cached 1s alternating with slow uncached 35s prefill.
    let mut count = 1u64;
    let mut sum = 1.0f64;
    p.update(
        start,
        Sample {
            active: 1,
            ttft: Some((count, sum)),
        },
    );
    for (i, sample_secs) in [35.0, 1.0, 35.0, 1.0].into_iter().enumerate() {
        count += 1;
        sum += sample_secs;
        let t = start + Duration::from_secs(((i + 1) * 10) as u64);
        p.update(
            t,
            Sample {
                active: 1,
                ttft: Some((count, sum)),
            },
        );
    }
    let after = start + Duration::from_secs(40);
    // Even immediately after a 1s cached hit, variance-aware TTFT penalty must retain >= 25s.
    let (_, ttft_penalty) = p.delay_for(after, Phase::FirstByte);
    assert!(
        ttft_penalty >= 25,
        "expected variance-aware TTFT penalty >= 25s, got {ttft_penalty}s"
    );

    // Decode gap pressure alone (with zero TTFT pressure) must tighten concurrent prefill admission.
    let mut decode_only = Pressure::default();
    decode_only.observe_gap_peak(start, Duration::from_secs(90));
    decode_only.observe_gap(start, Duration::from_secs(90));
    let tightened = decode_only.effective_prefill_budget(start, 1_048_576);
    assert!(
        tightened < 524_288,
        "expected decode gap pressure to tighten prefill budget below 512 KiB, got {tightened}"
    );

    // Active decode stall tightens prefill admission without self-extending timeout delay.
    let mut stall_only = Pressure::default();
    stall_only.report_active_stall(1, Duration::from_secs(90));
    assert_eq!(stall_only.delay_for(start, Phase::ChunkInterval), (0, 0));
    assert!(stall_only.effective_prefill_budget(start, 1_048_576) < 524_288);
    stall_only.clear_active_stall(1);
    assert_eq!(
        stall_only.effective_prefill_budget(start, 1_048_576),
        1_048_576
    );
}

#[test]
fn gap_peak_decays_over_gap_expiry_window() {
    let start = Instant::now();
    let mut p = Pressure::default();
    p.observe_gap(start, Duration::from_secs(100));
    assert_eq!(p.delay_for(start, Phase::ChunkInterval), (0, 95));
    // Subsequent fast stream lowers EWMA, while peak decays gradually instead of vanishing immediately.
    let mid = start + Duration::from_secs(60);
    p.observe_gap(mid, Duration::from_secs(1));
    let (_, mid_penalty) = p.delay_for(mid, Phase::ChunkInterval);
    assert!(
        mid_penalty >= 70,
        "expected decayed peak headroom, got {mid_penalty}s"
    );
    // After gap_expiry without updates, the gap tracker expires cleanly.
    assert_eq!(
        p.delay_for(
            mid + Duration::from_secs(p.policy.gap_expiry + 1),
            Phase::ChunkInterval
        ),
        (0, 0)
    );
}

#[cfg(test)]
impl Default for Pressure {
    fn default() -> Self {
        Self::new(crate::test_policy())
    }
}

#[test]
fn local_tail_and_admission_recover_independently() {
    let mut p = Pressure::default();
    let now = Instant::now();
    for seconds in [1., 1., 1., 1., 46.] {
        p.observe_first(now, 1024, seconds);
    }
    assert_eq!(p.quantiles(now, None), Some([1., 46., 46.]));
    assert_eq!(p.first_delay(now, 1024).1, 41);
    let base = 1 << 20;
    let low = p.effective_prefill_budget(now, base);
    let later = now + Duration::from_secs(p.policy.interval);
    assert!(p.effective_prefill_budget(later, base) > low);
    assert_eq!(p.first_delay(later, 1024).1, 41);
    p.timeout(later);
    assert_eq!(p.effective_prefill_budget(later, base), p.policy.step_bytes);
    let end = later + Duration::from_secs(600);
    assert_eq!(p.effective_prefill_budget(end, base), base);
    assert_eq!(p.first_delay(end, 1024).1, 0);
}
