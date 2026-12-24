//! Fixed-capacity per-frame ring buffer, min/max envelope downsampler, and the columns of the
//! frame-time graph.
//!
//! Lives in `millivolt-shared` so both `millivolt-telemetry` and `millivolt-overlay` can use the
//! exact same spike-preserving math without coupling `overlay` to telemetry drivers.

use crate::telemetry::FrameSample;

/// Default frametime history capacity: the graph's window plus its delay (6.5 s) up to 1,200 FPS.
pub const DEFAULT_RING_CAPACITY: usize = 8_192;

/// Default horizontal time span shown on the frametime graph (5.0 seconds across the graph width,
/// so 60 FPS and 360 FPS games scroll at the exact same calm visual speed).
pub const DEFAULT_GRAPH_WINDOW_MS: f64 = 5_000.0;

/// One pixel-column vertical envelope produced by [`downsample_min_max`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnvelopeBucket {
    pub min_ms: f32,
    pub max_ms: f32,
    pub last_ms: f32,
}

/// One column of the frame-time graph: the frames on screen during a fixed stretch of time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphColumn {
    /// The column covers `index * column_ms` to `(index + 1) * column_ms`.
    pub index: i64,
    pub min_ms: f32,
    pub max_ms: f32,
    /// Average weighted by how long each frame lasted within the column.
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

    /// The graph's columns from `first` to `last`, each `column_ms` wide. See [`graph_columns`].
    pub fn graph_columns(&self, column_ms: f64, first: i64, last: i64) -> Vec<GraphColumn> {
        graph_columns(self.iter(), column_ms, first, last)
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

/// Sort chronological `samples` into columns of `column_ms`, from column `first` to `last`.
///
/// A frame counts in every column it was on screen in, from the present before it to its own
/// (`t_ms`), so a slow frame is as wide as it was long and leaves no hole. Columns are fixed in
/// time, so a finished one never changes, whatever part of the graph is asked for. Columns that no
/// frame covers are left out.
pub fn graph_columns(
    samples: impl IntoIterator<Item = FrameSample>,
    column_ms: f64,
    first: i64,
    last: i64,
) -> Vec<GraphColumn> {
    /// More than a graph is ever wide in pixels.
    const MOST_COLUMNS: i64 = 16_384;
    if !column_ms.is_finite() || column_ms <= 0.0 || last < first || last - first >= MOST_COLUMNS {
        return Vec::new();
    }
    #[derive(Clone, Copy)]
    struct Sum {
        min_ms: f32,
        max_ms: f32,
        weighted: f64,
        covered_ms: f64,
    }
    let mut sums = vec![
        Sum {
            min_ms: f32::INFINITY,
            max_ms: f32::NEG_INFINITY,
            weighted: 0.0,
            covered_ms: 0.0,
        };
        (last - first + 1) as usize
    ];
    let (from, to) = (first as f64 * column_ms, (last + 1) as f64 * column_ms);
    for sample in samples {
        let end = sample.t_ms.min(to);
        let start = (sample.t_ms - f64::from(sample.frametime_ms)).max(from);
        if start >= end {
            continue;
        }
        let mut column = ((start / column_ms).floor() as i64).max(first);
        while column <= last {
            let column_start = column as f64 * column_ms;
            let covered = end.min(column_start + column_ms) - start.max(column_start);
            if covered > 0.0 {
                let sum = &mut sums[(column - first) as usize];
                sum.min_ms = sum.min_ms.min(sample.frametime_ms);
                sum.max_ms = sum.max_ms.max(sample.frametime_ms);
                sum.weighted += f64::from(sample.frametime_ms) * covered;
                sum.covered_ms += covered;
            }
            if column_start + column_ms >= end {
                break;
            }
            column += 1;
        }
    }
    sums.iter()
        .zip(first..)
        .filter(|(sum, _)| sum.covered_ms > 0.0)
        .map(|(sum, index)| GraphColumn {
            index,
            min_ms: sum.min_ms,
            max_ms: sum.max_ms,
            avg_ms: (sum.weighted / sum.covered_ms) as f32,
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

    fn run(frametimes: impl IntoIterator<Item = f32>) -> Vec<FrameSample> {
        let mut t_ms = 1_000.0;
        frametimes
            .into_iter()
            .map(|frametime_ms| {
                t_ms += f64::from(frametime_ms);
                FrameSample { t_ms, frametime_ms }
            })
            .collect()
    }

    #[test]
    fn finished_columns_never_change() {
        let samples = run((0..2_160).map(|i| if i % 97 == 0 { 28.5 } else { 2.78 }));
        let newest = samples.last().unwrap().t_ms;
        let last = (newest / 23.6).floor() as i64 - 1;
        let now = graph_columns(samples.iter().copied(), 23.6, last - 150, last);
        assert_eq!(now.len(), 151);
        // Earlier, with fewer frames, and with another part of the graph in view.
        let half = &samples[..samples.len() - 100];
        let finished = (half.last().unwrap().t_ms / 23.6).floor() as i64 - 1;
        let before = graph_columns(half.iter().copied(), 23.6, last - 170, finished);
        for column in before.iter().filter(|c| c.index >= last - 150) {
            assert!(now.contains(column));
        }
    }

    #[test]
    fn a_slow_frame_is_as_wide_as_it_was_long() {
        // 1,000 to 1,100 ms at 10 ms, one frame of 300 ms, then 10 ms again.
        let samples = run([10.0; 10].into_iter().chain([300.0]).chain([10.0; 20]));
        let columns = graph_columns(samples, 50.0, 20, 31);
        let indices: Vec<i64> = columns.iter().map(|c| c.index).collect();
        assert_eq!(indices, (20..32).collect::<Vec<_>>(), "no holes");
        for column in &columns {
            let slow = (22..28).contains(&column.index);
            let expected = if slow { 300.0 } else { 10.0 };
            assert_eq!(column.max_ms, expected, "column {}", column.index);
            assert!((column.avg_ms - expected).abs() < 0.01);
        }
    }

    #[test]
    fn every_spike_is_kept_and_empty_time_is_left_out() {
        let mut samples = run([4.0; 50]);
        samples[20].frametime_ms = 9.0;
        let peak = |columns: &[GraphColumn]| columns.iter().map(|c| c.max_ms).fold(0.0, f32::max);
        let columns = graph_columns(samples.iter().copied(), 25.0, 0, 200);
        assert_eq!(peak(&columns), 9.0);
        assert_eq!((columns[0].index, columns.len()), (40, 8));
        for (column_ms, first, last) in [(0.0, 0, 9), (f64::NAN, 0, 9), (25.0, 9, 0)] {
            assert!(graph_columns(samples.iter().copied(), column_ms, first, last).is_empty());
        }
    }
}
