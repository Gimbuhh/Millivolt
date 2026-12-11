//! Deterministic parts of the workload: the integer check calculation (mirrored exactly by the
//! WGSL kernel, so the GPU result can be compared with a CPU reference) and the seeded Phase 1
//! load-step schedule.

/// PCG hash (O'Neill), identical to `pcg()` in the WGSL check kernel.
pub fn pcg(x: u32) -> u32 {
    let v = x.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let w = ((v >> ((v >> 28) + 4)) ^ v).wrapping_mul(277_803_737);
    (w >> 22) ^ w
}

/// 32-bit seed of the check kernel derived from the workload seed.
pub fn check_seed(seed: u64) -> u32 {
    seed as u32 ^ (seed >> 32) as u32
}

/// One element of the check calculation: `rounds` chained hashes of `seed ^ idx`.
pub fn check_value(seed: u32, idx: u32, rounds: u32) -> u32 {
    let mut x = seed ^ idx;
    for i in 0..rounds {
        x = pcg(x.wrapping_add(i));
    }
    x
}

/// CPU reference for every element (uploaded once; the GPU recomputes and compares each frame).
pub fn check_reference(seed: u32, count: u32, rounds: u32) -> Vec<u32> {
    (0..count)
        .map(|idx| check_value(seed, idx, rounds))
        .collect()
}

/// xorshift64* — small, deterministic, no dependency.
#[derive(Clone, Debug)]
pub struct XorShift(u64);

impl XorShift {
    pub fn new(seed: u64) -> Self {
        Self(seed.max(1))
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: u32, hi: u32) -> u32 {
        lo + (self.next_u64() % u64::from(hi - lo + 1)) as u32
    }
}

/// One Phase 1 segment: heavy (top of the V/F curve) or light, for `ms` milliseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub heavy: bool,
    pub ms: u32,
}

/// Phase 1 transient load steps (§8.B): alternating heavy/light segments of 100–800 ms, from the
/// fixed seed, covering at least `total_ms`.
pub fn phase1_schedule(seed: u64, total_ms: u32) -> Vec<Segment> {
    let mut rng = XorShift::new(seed);
    let mut out = Vec::new();
    let mut t = 0u32;
    let mut heavy = true;
    while t < total_ms {
        let ms = rng.range(100, 800);
        out.push(Segment { heavy, ms });
        t = t.saturating_add(ms);
        heavy = !heavy;
    }
    out
}

/// Whether the schedule is heavy at `t_ms` into Phase 1.
pub fn heavy_at(schedule: &[Segment], t_ms: u32) -> bool {
    let mut acc = 0u32;
    for seg in schedule {
        acc = acc.saturating_add(seg.ms);
        if t_ms < acc {
            return seg.heavy;
        }
    }
    true
}

/// Length of the load-steps part of the stress cycle.
pub fn stress_steps_ms() -> u32 {
    millivolt_shared::STRESS_CYCLE
        .iter()
        .find(|(load, _)| *load == millivolt_shared::StressLoad::Steps)
        .map_or(15_000, |(_, ms)| *ms)
}

/// Which part of the repeating stress cycle runs `t_ms` into the test, and how far into it.
pub fn stress_at(t_ms: u64) -> (millivolt_shared::StressLoad, u32) {
    let cycle: u64 = millivolt_shared::STRESS_CYCLE
        .iter()
        .map(|(_, ms)| u64::from(*ms))
        .sum();
    let mut t = t_ms % cycle.max(1);
    for (load, ms) in millivolt_shared::STRESS_CYCLE {
        if t < u64::from(ms) {
            return (load, t as u32);
        }
        t -= u64::from(ms);
    }
    (millivolt_shared::StressLoad::Sustained, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::StressLoad;

    #[test]
    fn stress_cycle_repeats_every_minute() {
        assert_eq!(stress_at(0), (StressLoad::Sustained, 0));
        assert_eq!(stress_at(29_999), (StressLoad::Sustained, 29_999));
        assert_eq!(stress_at(30_000), (StressLoad::Steps, 0));
        assert_eq!(stress_at(45_500), (StressLoad::LightBoost, 500));
        assert_eq!(stress_at(60_000), (StressLoad::Sustained, 0));
        assert_eq!(stress_at(61 * 60_000 + 31_000), (StressLoad::Steps, 1_000));
        assert_eq!(stress_steps_ms(), 15_000);
    }

    #[test]
    fn check_reference_is_deterministic_and_sensitive() {
        let a = check_reference(0x1234, 64, 32);
        let b = check_reference(0x1234, 64, 32);
        assert_eq!(a, b);
        assert_ne!(a, check_reference(0x1235, 64, 32));
        // Known value guards against accidental changes to the kernel mirror.
        assert_eq!(pcg(0), 129_708_002);
        assert_eq!(check_value(0, 0, 0), 0);
    }

    #[test]
    fn phase1_schedule_alternates_with_seeded_bounded_steps() {
        let s = phase1_schedule(millivolt_shared::WORKLOAD_SEED, 20_000);
        assert_eq!(s, phase1_schedule(millivolt_shared::WORKLOAD_SEED, 20_000));
        assert!(s.iter().map(|x| x.ms).sum::<u32>() >= 20_000);
        assert!(s.iter().all(|x| (100..=800).contains(&x.ms)));
        assert!(s.windows(2).all(|w| w[0].heavy != w[1].heavy));
        assert!(s[0].heavy);
        assert!(heavy_at(&s, 0));
        assert_eq!(heavy_at(&s, s[0].ms), s[1].heavy);
    }
}
