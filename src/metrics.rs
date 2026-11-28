//! Opt-in timing diagnostics. No per-frame clocks, buffers, or presentation
//! feedback requests are added when STARRY_METRICS is not set to 1.
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};

const SAMPLE_LIMIT: usize = 8192;

#[derive(Default)]
struct Samples {
    values: Vec<f64>,
    dropped: u64,
}

impl Samples {
    fn allocated() -> Self {
        Self {
            values: Vec::with_capacity(SAMPLE_LIMIT),
            dropped: 0,
        }
    }

    fn push(&mut self, value: f64) {
        if !value.is_finite() || value < 0. {
            return;
        }
        if self.values.len() < SAMPLE_LIMIT {
            self.values.push(value);
        } else {
            self.dropped += 1;
        }
    }

    fn reset(&mut self) {
        self.values.clear();
        self.dropped = 0;
    }

    fn report(&self) -> Value {
        if self.values.is_empty() {
            return json!({"samples": 0, "dropped": self.dropped});
        }
        // Sorting is done only on an explicit diagnostics request, not per frame.
        let mut sorted = self.values.clone();
        sorted.sort_unstable_by(f64::total_cmp);
        let quantile = |q: f64| {
            sorted[((q * sorted.len() as f64).ceil() as usize)
                .saturating_sub(1)
                .min(sorted.len() - 1)]
        };
        json!({
            "samples": sorted.len(), "dropped": self.dropped,
            "mean_ms": sorted.iter().sum::<f64>() / sorted.len() as f64,
            "min_ms": sorted[0], "p50_ms": quantile(0.5),
            "p95_ms": quantile(0.95), "p99_ms": quantile(0.99),
            "max_ms": sorted[sorted.len()-1],
            "over_25_ms": sorted.iter().filter(|v| **v > 25.).count(),
            "over_33_34_ms": sorted.iter().filter(|v| **v > 33.34).count(),
        })
    }
}

struct OutputMetrics {
    submitted: u64,
    presented: u64,
    discarded: u64,
    non_monotonic: u64,
    last_submit: Option<Instant>,
    last_present: Option<u64>,
    submit_intervals: Samples,
    present_intervals: Samples,
    draw_wall: Samples,
    flags: u32,
    refresh_ns: u32,
}

impl Default for OutputMetrics {
    fn default() -> Self {
        Self {
            submitted: 0,
            presented: 0,
            discarded: 0,
            non_monotonic: 0,
            last_submit: None,
            last_present: None,
            submit_intervals: Samples::allocated(),
            present_intervals: Samples::allocated(),
            draw_wall: Samples::allocated(),
            flags: 0,
            refresh_ns: 0,
        }
    }
}

impl OutputMetrics {
    fn reset(&mut self) {
        self.submitted = 0;
        self.presented = 0;
        self.discarded = 0;
        self.non_monotonic = 0;
        self.last_submit = None;
        self.last_present = None;
        self.flags = 0;
        self.refresh_ns = 0;
        self.submit_intervals.reset();
        self.present_intervals.reset();
        self.draw_wall.reset();
    }
}

#[derive(Clone, Copy, Debug)]
pub struct FrameToken {
    pub output: u32,
    pub epoch: u64,
}

pub struct Metrics {
    pub enabled: bool,
    pub epoch: u64,
    pub presentation_supported: bool,
    pub clock_id: Option<u32>,
    started: Instant,
    outputs: BTreeMap<u32, OutputMetrics>,
    particle_peak: usize,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Metrics {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            epoch: 0,
            presentation_supported: false,
            clock_id: None,
            started: Instant::now(),
            outputs: BTreeMap::new(),
            particle_peak: 0,
        }
    }

    pub fn reset(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.started = Instant::now();
        self.particle_peak = 0;
        for output in self.outputs.values_mut() {
            output.reset();
        }
    }

    pub fn particles(&mut self, count: usize) {
        if self.enabled {
            self.particle_peak = self.particle_peak.max(count);
        }
    }

    pub fn submitted(&mut self, output: u32, at: Instant, draw_ms: f64) {
        if !self.enabled {
            return;
        }
        let metrics = self.outputs.entry(output).or_default();
        if let Some(previous) = metrics.last_submit {
            metrics
                .submit_intervals
                .push(at.duration_since(previous).as_secs_f64() * 1000.);
        }
        metrics.last_submit = Some(at);
        metrics.submitted += 1;
        metrics.draw_wall.push(draw_ms);
    }

    pub fn presented(&mut self, token: FrameToken, ns: u64, refresh: u32, flags: u32) {
        if !self.enabled || token.epoch != self.epoch {
            return;
        }
        let metrics = self.outputs.entry(token.output).or_default();
        metrics.presented += 1;
        metrics.flags |= flags;
        metrics.refresh_ns = refresh;
        if let Some(previous) = metrics.last_present {
            if ns > previous {
                metrics.present_intervals.push((ns - previous) as f64 / 1e6);
            } else {
                metrics.non_monotonic += 1;
            }
        }
        metrics.last_present = Some(ns);
    }

    pub fn discarded(&mut self, token: FrameToken) {
        if self.enabled && token.epoch == self.epoch {
            self.outputs.entry(token.output).or_default().discarded += 1;
        }
    }

    pub fn report(&self) -> Value {
        let outputs: Vec<_> = self
            .outputs
            .iter()
            .map(|(id, m)| {
                json!({
                    "output_id": id, "submitted": m.submitted, "presented": m.presented,
                    "discarded": m.discarded, "non_monotonic_presentations": m.non_monotonic,
                    "presentation_flags_or": m.flags, "refresh_ns": m.refresh_ns,
                    "submit_interval": m.submit_intervals.report(),
                    "present_interval": m.present_intervals.report(),
                    "draw_wall": m.draw_wall.report(),
                })
            })
            .collect();
        json!({"enabled": self.enabled, "elapsed_s": self.started.elapsed().as_secs_f64(),
            "presentation_supported": self.presentation_supported, "presentation_clock_id": self.clock_id,
            "particle_peak": self.particle_peak, "sample_limit": SAMPLE_LIMIT, "outputs": outputs})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_does_not_collect() {
        let mut m = Metrics::new(false);
        m.submitted(1, Instant::now(), 1.);
        m.presented(
            FrameToken {
                output: 1,
                epoch: 0,
            },
            100,
            0,
            0,
        );
        assert!(m.outputs.is_empty());
    }
    #[test]
    fn reset_ignores_old_feedback_and_reuses_buffers() {
        let mut m = Metrics::new(true);
        m.submitted(1, Instant::now(), 1.);
        let cap = m.outputs[&1].draw_wall.values.capacity();
        m.reset();
        m.presented(
            FrameToken {
                output: 1,
                epoch: 0,
            },
            100,
            0,
            0,
        );
        assert_eq!(m.outputs[&1].presented, 0);
        assert_eq!(m.outputs[&1].draw_wall.values.capacity(), cap);
        m.presented(
            FrameToken {
                output: 1,
                epoch: 1,
            },
            1_000_000,
            0,
            1,
        );
        m.presented(
            FrameToken {
                output: 1,
                epoch: 1,
            },
            17_000_000,
            0,
            1,
        );
        assert_eq!(m.outputs[&1].present_intervals.values, vec![16.]);
    }
    #[test]
    fn bounded_samples_and_percentiles() {
        let mut s = Samples::allocated();
        for _ in 0..SAMPLE_LIMIT + 100 {
            s.push(16.);
        }
        s.push(f64::NAN);
        assert_eq!(s.values.len(), SAMPLE_LIMIT);
        assert_eq!(s.dropped, 100);
        assert_eq!(s.report()["p99_ms"], 16.);
    }
}
