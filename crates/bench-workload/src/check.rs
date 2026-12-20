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

/// Phase 1 transient load steps: alternating heavy/light segments of 100–800 ms, from the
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

/// Length of the load-steps part of `cycle`.
pub fn stress_steps_ms(cycle: millivolt_shared::StressCycle) -> u32 {
    cycle
        .parts()
        .iter()
        .find(|(load, _)| *load == millivolt_shared::StressLoad::Steps)
        .map_or(10_000, |(_, ms)| *ms)
}

/// The stress test's game-like load with Classic: evenly paced frames, one every
/// [`GAME_LIKE_PERIOD_US`], in holds of `(ms, raymarch steps)`. The driver lowers the clock slowly (about 10 s from the
/// top to a medium clock) and raises it quickly, so the long first hold walks the clock down
/// from the top through the medium range and the shorter, larger ones step it back up. Measured
/// 2026-12-11 (RTX 5070 Ti, driver 621.47, 2850 MHz / 840 mV custom curve): 96 steps settled at
/// about 2070 MHz, 112 at 2340, 128 at 2680, 144 at the top clock; 89–102 W.
pub const GAME_LIKE_HOLDS: [(u32, u32); 3] = [(8_000, 96), (3_500, 112), (3_500, 128)];
/// 250 frames per second.
pub const GAME_LIKE_PERIOD_US: u64 = 4_000;
/// The game-like load with Cold Current: full-size frames, evenly paced one every `period` µs
/// in the holds of [`GAME_LIKE_HOLDS`] (whose step counts are Classic's). A longer period gives
/// the card less work, so the clock settles lower. Measured 2026-12-12 (RTX 5070 Ti, stock,
/// `route_check::nvidia_loads`, median of the last 5 s of 15): 9.3 ms settled at 2280 MHz
/// (Classic's 96 steps: 2287), 8.4 ms at 2542 (112 steps: 2497), 7.6 ms at 2700 (128 steps:
/// 2670); 122–145 W. At 7 ms and faster the card stayed at its top clock.
pub const COLD_CURRENT_GAME_LIKE_US: [u64; 3] = [9_300, 8_400, 7_600];

/// Which game-like hold runs `into_ms` into that part of the cycle, for the cycle's hold
/// lengths (`StressCycle::game_like_holds_ms`).
pub fn game_like_hold(holds_ms: [u32; 3], into_ms: u32) -> usize {
    let mut t = into_ms;
    for (i, ms) in holds_ms.iter().enumerate() {
        if t < *ms {
            return i;
        }
        t -= ms;
    }
    holds_ms.len() - 1
}

/// Classic's raymarch steps for the game-like frame `into_ms` into that part of the cycle.
pub fn game_like_steps(holds_ms: [u32; 3], into_ms: u32) -> u32 {
    GAME_LIKE_HOLDS[game_like_hold(holds_ms, into_ms)].1
}

#[cfg(test)]
mod tests {
    use super::*;
    use millivolt_shared::{StressCycle, StressLoad};

    const FULL: [u32; 3] = StressCycle::Full.game_like_holds_ms();

    fn stress_at(t_ms: u64) -> (StressLoad, u32) {
        StressCycle::Full.at(t_ms)
    }

    #[test]
    fn stress_cycle_repeats_every_minute() {
        assert_eq!(stress_at(0), (StressLoad::Sustained, 0));
        assert_eq!(stress_at(24_999), (StressLoad::Sustained, 24_999));
        assert_eq!(stress_at(25_000), (StressLoad::Steps, 0));
        assert_eq!(stress_at(35_500), (StressLoad::LightBoost, 500));
        assert_eq!(stress_at(45_000), (StressLoad::GameLike, 0));
        assert_eq!(stress_at(59_999), (StressLoad::GameLike, 14_999));
        assert_eq!(stress_at(60_000), (StressLoad::Sustained, 0));
        assert_eq!(stress_at(61 * 60_000 + 26_000), (StressLoad::Steps, 1_000));
        assert_eq!(stress_steps_ms(StressCycle::Full), 10_000);
        assert_eq!(stress_steps_ms(StressCycle::Screening), 5_000);
    }

    #[test]
    fn game_like_holds_fill_their_part_of_the_cycle() {
        let part = millivolt_shared::STRESS_CYCLE
            .iter()
            .find(|(load, _)| *load == StressLoad::GameLike)
            .map(|(_, ms)| *ms);
        let holds: u32 = GAME_LIKE_HOLDS.iter().map(|(ms, _)| ms).sum();
        assert_eq!(part, Some(holds));
        assert_eq!(GAME_LIKE_HOLDS.map(|(ms, _)| ms), FULL);
        assert_eq!(game_like_steps(FULL, 0), 96);
        assert_eq!(game_like_steps(FULL, 7_999), 96);
        assert_eq!(game_like_steps(FULL, 8_000), 112);
        assert_eq!(game_like_steps(FULL, 11_500), 128);
        assert_eq!(game_like_steps(FULL, 20_000), 128);
        assert_eq!(game_like_hold(FULL, 7_999), 0);
        assert_eq!(game_like_hold(FULL, 8_000), 1);
        assert_eq!(game_like_hold(FULL, 20_000), 2);
        // The screening mix keeps all three holds, shorter.
        let short = StressCycle::Screening.game_like_holds_ms();
        assert_eq!(game_like_hold(short, 4_999), 0);
        assert_eq!(game_like_hold(short, 5_000), 1);
        assert_eq!(game_like_hold(short, 7_500), 2);
        assert_eq!(game_like_steps(short, 9_999), 128);
        // Cold Current's holds give the card more work each time, like Classic's.
        assert!(COLD_CURRENT_GAME_LIKE_US.windows(2).all(|w| w[0] > w[1]));
        // Rising holds, below the full frame.
        assert!(GAME_LIKE_HOLDS.windows(2).all(|w| w[0].1 < w[1].1));
        assert!(
            GAME_LIKE_HOLDS
                .iter()
                .all(|(_, s)| *s < crate::gpu::HEAVY_STEPS)
        );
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
