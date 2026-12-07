//! Fixed-capacity per-frame ring buffer and min/max envelope downsampler (AGENTS.md §8.A).
//!
//! Ensures that when there are more frame samples than pixel columns in the frametime graph,
//! every single-frame spike (maximum) and floor (minimum) is preserved verbatim.

use millivolt_shared::FrameSample;

/// Default frametime history capacity (~300 samples, AGENTS.md §8.A).
pub const DEFAULT_RING_CAPACITY: usize = 300;

/// One pixel-column vertical envelope produced by [`downsample_min_max`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvelopeBucket {
    pub min_ms: f32,
    pub max_ms: f32,
    pub last_ms: f32,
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

    /// Materialize samples in chronological order (oldest → newest).
    pub fn ordered_samples(&self) -> Vec<FrameSample> {
        self.iter().collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn sample(i: usize, ft: f32) -> FrameSample {
        FrameSample {
            t_ms: i as f64 * 8.0,
            frametime_ms: ft,
        }
    }

    #[test]
    fn ring_buffer_overwrites_oldest_and_filters_invalid_samples() {
        let mut rb = FrameRingBuffer::new(3);
        rb.push(sample(0, 0.0)); // ignored
        rb.push(sample(1, -5.0)); // ignored
        rb.push(sample(2, f32::NAN)); // ignored
        assert!(rb.is_empty());

        rb.push(sample(1, 5.0));
        rb.push(sample(2, 6.0));
        rb.push(sample(3, 25.0)); // spike
        rb.push(sample(4, 7.0)); // evicts 5.0

        let vals: Vec<f32> = rb.iter().map(|s| s.frametime_ms).collect();
        assert_eq!(vals, vec![6.0, 25.0, 7.0]);
        assert_eq!(rb.min_max_frametime_ms(), Some((6.0, 25.0)));

        rb.clear();
        assert!(rb.is_empty());
        assert_eq!(rb.min_max_frametime_ms(), None);
    }

    #[test]
    fn downsample_preserves_isolated_single_frame_spike() {
        let mut samples: Vec<FrameSample> = (0..300).map(|i| sample(i, 8.33)).collect();
        samples[137].frametime_ms = 87.5; // single stutter spike

        let buckets = downsample_min_max(&samples, 60);
        assert_eq!(buckets.len(), 60);
        let peak = buckets
            .iter()
            .map(|b| b.max_ms)
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(peak, 87.5);
    }

    proptest! {
        #[test]
        fn prop_downsample_never_loses_global_spike_or_floor(
            frametimes in prop::collection::vec(0.1f32..500.0f32, 1..600),
            columns in 1usize..400usize,
        ) {
            let samples: Vec<FrameSample> = frametimes
                .iter()
                .enumerate()
                .map(|(i, &ft)| sample(i, ft))
                .collect();

            let expected_min = frametimes.iter().copied().fold(f32::INFINITY, f32::min);
            let expected_max = frametimes.iter().copied().fold(f32::NEG_INFINITY, f32::max);

            let buckets = downsample_min_max(&samples, columns);
            prop_assert_eq!(buckets.len(), samples.len().min(columns));

            let got_min = buckets.iter().map(|b| b.min_ms).fold(f32::INFINITY, f32::min);
            let got_max = buckets.iter().map(|b| b.max_ms).fold(f32::NEG_INFINITY, f32::max);

            prop_assert_eq!(got_min, expected_min);
            prop_assert_eq!(got_max, expected_max);

            for b in &buckets {
                prop_assert!(b.min_ms <= b.last_ms);
                prop_assert!(b.last_ms <= b.max_ms);
            }
        }

        #[test]
        fn prop_ring_buffer_retains_exact_last_n_chronological_samples(
            capacity in 1usize..128usize,
            frametimes in prop::collection::vec(0.1f32..250.0f32, 0..400),
        ) {
            let mut rb = FrameRingBuffer::new(capacity);
            let samples: Vec<FrameSample> = frametimes
                .iter()
                .enumerate()
                .map(|(i, &ft)| sample(i, ft))
                .collect();
            rb.push_slice(&samples);

            let expected_start = samples.len().saturating_sub(capacity);
            let expected = &samples[expected_start..];
            prop_assert_eq!(rb.len(), expected.len());
            prop_assert_eq!(rb.ordered_samples(), expected);
        }
    }
}
