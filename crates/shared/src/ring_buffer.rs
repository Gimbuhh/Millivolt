//! Fixed-capacity per-frame ring buffer, min/max envelope downsampler, and invariant fixed-time
//! bucket projector (AGENTS.md §8.A).
//!
//! Lives in `millivolt-shared` so both `millivolt-telemetry` and `millivolt-overlay` can use the
//! exact same spike-preserving math without coupling `overlay` to telemetry drivers (§3.B).

use crate::telemetry::FrameSample;

/// Default frametime history capacity (`4096` samples: covers a 5.0 s visible window plus up to
/// 1.25 s of adaptive jitter buffer even at 500-600 FPS without losing spikes, AGENTS.md §8.A).
pub const DEFAULT_RING_CAPACITY: usize = 4_096;

/// Default horizontal time span shown on the frametime graph (5.0 seconds across the graph width,
/// so 60 FPS and 360 FPS games scroll at the exact same calm visual speed).
pub const DEFAULT_GRAPH_WINDOW_MS: f64 = 5_000.0;

/// Fixed absolute-time bucket width (ms) for flicker-free scrolling. Because each sample's bucket
/// index `floor(t_ms / bucket_ms)` is invariant as time advances, completed buckets never mutate
/// or alias across pixel columns while gliding smoothly left.
pub const DEFAULT_GRAPH_BUCKET_MS: f64 = 25.0;

/// One pixel-column vertical envelope produced by [`downsample_min_max`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvelopeBucket {
    pub min_ms: f32,
    pub max_ms: f32,
    pub last_ms: f32,
}

/// Invariant fixed-time bucket produced by [`downsample_fixed_time_buckets`] for smooth,
/// zero-shimmer 60 Hz sub-pixel scrolling while preserving every single-frame spike.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixedTimeBucket {
    /// Bucket center timestamp in ms.
    pub bucket_t_ms: f64,
    /// Continuous normalized horizontal position (`1.0` = `t_head_ms` at right edge; may extend
    /// slightly outside `0.0..=1.0` by 1-2 buckets for seamless clip entry/exit).
    pub x_norm: f32,
    pub min_ms: f32,
    pub max_ms: f32,
    pub avg_ms: f32,
}

/// Fixed-capacity circular buffer of per-frame [`FrameSample`]s with O(1) steady-state pushes.
#[derive(Clone, Debug)]
pub struct FrameRingBuffer {
    buf: Vec<FrameSample>,
    capacity: usize,
    head: usize,
    len: usize,
}

impl Default for FrameRingBuffer {
    fn default() -> Self {
        Self::new(DEFAULT_RING_CAPACITY)
    }
}

impl FrameRingBuffer {
    /// Create a ring buffer holding up to `capacity` samples (clamped to at least 1).
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(1);
        Self {
            buf: Vec::with_capacity(capacity),
            capacity,
            head: 0,
            len: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Remove all stored samples (called when switching target PIDs).
    pub fn clear(&mut self) {
        self.buf.clear();
        self.head = 0;
        self.len = 0;
    }

    /// Push a single sample, overwriting the oldest sample if full.
    /// Non-finite or non-positive frametimes are ignored to protect graph scaling.
    pub fn push(&mut self, sample: FrameSample) {
        if !sample.frametime_ms.is_finite()
            || sample.frametime_ms <= 0.0
            || !sample.t_ms.is_finite()
        {
            return;
        }
        if self.buf.len() < self.capacity {
            self.buf.push(sample);
            self.len = self.buf.len();
            self.head = self.len % self.capacity;
        } else {
            self.buf[self.head] = sample;
            self.head = (self.head + 1) % self.capacity;
            self.len = self.capacity;
        }
    }

    /// Push a slice of samples in chronological order.
    pub fn push_slice(&mut self, samples: &[FrameSample]) {
        for &s in samples {
            self.push(s);
        }
    }

    /// Iterate stored samples from oldest to newest.
    pub fn iter(&self) -> impl Iterator<Item = FrameSample> + '_ {
        let start = if self.len < self.capacity {
            0
        } else {
            self.head
        };
        (0..self.len).map(move |i| self.buf[(start + i) % self.capacity])
    }

    /// Materialize samples in chronological order (oldest -> newest).
    pub fn ordered_samples(&self) -> Vec<FrameSample> {
        self.iter().collect()
    }

    /// Latest pushed sample, if any.
    pub fn latest(&self) -> Option<FrameSample> {
        if self.len == 0 {
            return None;
        }
        let idx = if self.head == 0 {
            self.capacity - 1
        } else {
            self.head - 1
        };
        self.buf.get(idx).copied()
    }

    /// Global `(min_ms, max_ms)` across all buffered samples, or `None` if empty.
    pub fn min_max_frametime_ms(&self) -> Option<(f32, f32)> {
        let mut iter = self.iter();
        let first = iter.next()?;
        let mut min_v = first.frametime_ms;
        let mut max_v = first.frametime_ms;
        for s in iter {
            if s.frametime_ms < min_v {
                min_v = s.frametime_ms;
            }
            if s.frametime_ms > max_v {
                max_v = s.frametime_ms;
            }
        }
        Some((min_v, max_v))
    }

    /// Downsample the buffered history into at most `columns` min/max buckets.
    pub fn downsample(&self, columns: usize) -> Vec<EnvelopeBucket> {
        let ordered = self.ordered_samples();
        downsample_min_max(&ordered, columns)
    }

    /// Downsample the buffered history into invariant absolute-time buckets for flicker-free
    /// sub-pixel scrolling anchored to `t_head_ms`.
    pub fn downsample_fixed_buckets(
        &self,
        t_head_ms: f64,
        window_ms: f64,
        bucket_ms: f64,
    ) -> Vec<FixedTimeBucket> {
        let ordered = self.ordered_samples();
        downsample_fixed_time_buckets(&ordered, t_head_ms, window_ms, bucket_ms)
    }
}

/// Partition `samples` into `min(samples.len(), columns)` contiguous non-empty buckets and compute
/// the exact `(min_ms, max_ms, last_ms)` envelope per bucket.
///
/// Guarantees that every single-frame spike in `samples` appears in the output (`max` of buckets
/// equals `max` of `samples`), and likewise for the global minimum.
pub fn downsample_min_max(samples: &[FrameSample], columns: usize) -> Vec<EnvelopeBucket> {
    let n = samples.len();
    if n == 0 || columns == 0 {
        return Vec::new();
    }

    if n <= columns {
        return samples
            .iter()
            .map(|s| EnvelopeBucket {
                min_ms: s.frametime_ms,
                max_ms: s.frametime_ms,
                last_ms: s.frametime_ms,
            })
            .collect();
    }

    let mut out = Vec::with_capacity(columns);
    for col in 0..columns {
        // Exact integer partition covering [0..n) with no gaps and no overlaps.
        let start = (col as u128 * n as u128 / columns as u128) as usize;
        let end = (((col + 1) as u128 * n as u128) / columns as u128) as usize;
        let slice = &samples[start..end.max(start + 1)];

        let mut min_v = slice[0].frametime_ms;
        let mut max_v = slice[0].frametime_ms;
        for s in &slice[1..] {
            if s.frametime_ms < min_v {
                min_v = s.frametime_ms;
            }
            if s.frametime_ms > max_v {
                max_v = s.frametime_ms;
            }
        }
        let last_v = slice[slice.len() - 1].frametime_ms;
        out.push(EnvelopeBucket {
            min_ms: min_v,
            max_ms: max_v,
            last_ms: last_v,
        });
    }
    out
}

/// Group chronological `samples` into **invariant absolute-time buckets** of width `bucket_ms`
/// (`bucket_id = floor(t_ms / bucket_ms)`), positioned continuously against `t_head_ms` across
/// `window_ms`.
///
/// Because bucket boundaries are locked to absolute timestamps rather than sliding with `t_head_ms`,
/// completed buckets never change their `(min_ms, max_ms, avg_ms)` as they scroll left, eliminating
/// bucket-aliasing flicker while preserving every single-frame stutter spike.
pub fn downsample_fixed_time_buckets(
    samples: &[FrameSample],
    t_head_ms: f64,
    window_ms: f64,
    bucket_ms: f64,
) -> Vec<FixedTimeBucket> {
    if samples.is_empty()
        || !t_head_ms.is_finite()
        || !window_ms.is_finite()
        || window_ms <= 0.0
        || !bucket_ms.is_finite()
        || bucket_ms <= 0.0
    {
        return Vec::new();
    }

    let t_min = t_head_ms - window_ms - bucket_ms * 2.0;
    let t_max = t_head_ms + bucket_ms * 2.0;

    struct Accum {
        bucket_id: i64,
        min_ms: f32,
        max_ms: f32,
        sum_ms: f64,
        count: u32,
    }

    let mut buckets: Vec<Accum> = Vec::with_capacity(((window_ms / bucket_ms) as usize) + 6);

    for s in samples {
        if !s.t_ms.is_finite() || s.t_ms < t_min || s.t_ms > t_max {
            continue;
        }
        let bid = (s.t_ms / bucket_ms).floor() as i64;
        if let Some(last) = buckets.last_mut() {
            if last.bucket_id == bid {
                if s.frametime_ms < last.min_ms {
                    last.min_ms = s.frametime_ms;
                }
                if s.frametime_ms > last.max_ms {
                    last.max_ms = s.frametime_ms;
                }
                last.sum_ms += f64::from(s.frametime_ms);
                last.count = last.count.saturating_add(1);
                continue;
            }
            if bid < last.bucket_id {
                // Merge slightly out-of-order frame into its existing bucket rather than
                // creating a non-monotonic jump backward in X.
                if let Some(existing) = buckets.iter_mut().rev().find(|b| b.bucket_id == bid) {
                    if s.frametime_ms < existing.min_ms {
                        existing.min_ms = s.frametime_ms;
                    }
                    if s.frametime_ms > existing.max_ms {
                        existing.max_ms = s.frametime_ms;
                    }
                    existing.sum_ms += f64::from(s.frametime_ms);
                    existing.count = existing.count.saturating_add(1);
                }
                continue;
            }
        }
        buckets.push(Accum {
            bucket_id: bid,
            min_ms: s.frametime_ms,
            max_ms: s.frametime_ms,
            sum_ms: f64::from(s.frametime_ms),
            count: 1,
        });
    }

    buckets
        .into_iter()
        .map(|b| {
            let bucket_t_ms = (b.bucket_id as f64 + 0.5) * bucket_ms;
            let x_norm = 1.0 - ((t_head_ms - bucket_t_ms) / window_ms) as f32;
            let avg_ms = (b.sum_ms / f64::from(b.count.max(1))) as f32;
            FixedTimeBucket {
                bucket_t_ms,
                x_norm,
                min_ms: b.min_ms,
                max_ms: b.max_ms,
                avg_ms,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(i: usize, ft: f32) -> FrameSample {
        FrameSample {
            t_ms: i as f64 * 8.0,
            frametime_ms: ft,
        }
    }

    #[test]
    fn ring_buffer_tracks_latest_and_evicts_oldest() {
        let mut rb = FrameRingBuffer::new(3);
        assert_eq!(rb.latest(), None);
        rb.push(sample(0, 6.0));
        rb.push(sample(1, 7.0));
        rb.push(sample(2, 24.0));
        assert_eq!(rb.latest().map(|s| s.frametime_ms), Some(24.0));
        rb.push(sample(3, 6.5));
        assert_eq!(rb.latest().map(|s| s.frametime_ms), Some(6.5));
        assert_eq!(
            rb.ordered_samples()
                .iter()
                .map(|s| s.frametime_ms)
                .collect::<Vec<_>>(),
            vec![7.0, 24.0, 6.5]
        );
    }

    #[test]
    fn fixed_time_buckets_are_invariant_and_preserve_360fps_spikes() {
        let mut samples = Vec::new();
        let mut t = 1_000.0;
        for i in 0..2_160 {
            let ft = if i == 100 {
                99.0 // outside 5 s window
            } else if i == 1_500 {
                28.5 // inside 5 s window
            } else {
                2.78
            };
            t += f64::from(ft);
            samples.push(FrameSample {
                t_ms: t,
                frametime_ms: ft,
            });
        }

        let b1 = downsample_fixed_time_buckets(&samples, t - 50.0, DEFAULT_GRAPH_WINDOW_MS, 25.0);
        let b2 = downsample_fixed_time_buckets(&samples, t - 34.0, DEFAULT_GRAPH_WINDOW_MS, 25.0);

        let s1 = b1.iter().find(|b| (b.max_ms - 28.5).abs() < 0.01).unwrap();
        let s2 = b2.iter().find(|b| (b.max_ms - 28.5).abs() < 0.01).unwrap();
        assert_eq!(s1.min_ms, s2.min_ms);
        assert_eq!(s1.max_ms, s2.max_ms);
        assert_eq!(s1.avg_ms, s2.avg_ms);
        assert!(s2.x_norm < s1.x_norm);
        assert!(((s1.x_norm - s2.x_norm) - (16.0 / 5000.0) as f32).abs() < 0.0005);
        // Older 99 ms spike outside 5 s window is excluded.
        assert!(b1.iter().all(|b| b.max_ms < 50.0));
    }
}
