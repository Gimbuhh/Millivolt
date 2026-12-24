//! Re-export of the shared fixed-capacity per-frame ring buffer, plus property-based invariant tests.

pub use millivolt_shared::ring_buffer::{
    DEFAULT_GRAPH_WINDOW_MS, DEFAULT_RING_CAPACITY, FrameRingBuffer,
};

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::FrameSample;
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

    /// Frame times from 0.1 ms up to (not including) `max_ms`, in steps of 0.01 ms. Drawn from
    /// integers because proptest 1.12's float ranges sometimes fail an internal assertion
    /// (`float_samplers.rs`: `self.low - result < initial.step`).
    fn frametime_ms(max_ms: f32) -> impl Strategy<Value = f32> {
        (10u32..(max_ms * 100.0) as u32).prop_map(|hundredths| hundredths as f32 / 100.0)
    }

    proptest! {
        #[test]
        fn prop_ring_buffer_retains_exact_last_n_chronological_samples(
            capacity in 1usize..128usize,
            frametimes in prop::collection::vec(frametime_ms(250.0), 0..400),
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
