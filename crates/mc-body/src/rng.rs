//! A deterministic PRNG: xoshiro256** seeded through SplitMix64.
//!
//! Every random decision the agent makes — reaction delays, tremor, which waypoint
//! slack to take — goes through this type, so a replay from the same seed is
//! **bit-exact**. That is what makes the determinism test meaningful and the
//! blindness test trustworthy: if two runs produce the same trace, the difference
//! between them really was the world and nothing else.
//!
//! Hand-rolled rather than depended on: the core workspace has zero external
//! dependencies by design, and a `rand` version bump must not silently change a
//! replay.
//!
//! Algorithm from Blackman & Vigna, "Scrambled Linear Pseudorandom Number
//! Generators" (2018). `xoshiro256**` was chosen over `xorshift` for the same
//! reason it was chosen by the reference implementations: it passes BigCrush and
//! is fast, and the `**` scrambler keeps low-order bits well distributed, which
//! matters because we take small ranges (`% 17` pixels).

/// A seeded, reproducible generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rng {
    s: [u64; 4],
}

impl Rng {
    /// Seed through SplitMix64.
    ///
    /// Seeding xoshiro directly from a small integer is a classic mistake: the
    /// first few outputs of adjacent seeds are correlated. SplitMix64 decorrelates
    /// them, so seed 1 and seed 2 produce unrelated streams.
    pub fn from_seed(seed: u64) -> Self {
        let mut sm = seed;
        let mut next = || {
            sm = sm.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = sm;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        let s = [next(), next(), next(), next()];
        Rng { s }
    }

    pub fn next_u64(&mut self) -> u64 {
        let result = self.s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = self.s[1] << 17;
        self.s[2] ^= self.s[0];
        self.s[3] ^= self.s[1];
        self.s[1] ^= self.s[2];
        self.s[0] ^= self.s[3];
        self.s[2] ^= t;
        self.s[3] = self.s[3].rotate_left(45);
        result
    }

    /// Uniform in `[0, 1)`.
    pub fn next_f64(&mut self) -> f64 {
        // 53 bits of mantissa: the most precision a f64 can hold without bias.
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Uniform in `[lo, hi)`. Returns `lo` if the range is empty or inverted.
    pub fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        if !(hi > lo) {
            return lo;
        }
        lo + self.next_f64() * (hi - lo)
    }

    /// Uniform integer in `[lo, hi)`.
    pub fn range_i32(&mut self, lo: i32, hi: i32) -> i32 {
        if hi <= lo {
            return lo;
        }
        let span = (hi as i64 - lo as i64) as u64;
        lo + (self.next_u64() % span) as i32
    }

    /// Standard normal via Box–Muller.
    pub fn next_normal(&mut self) -> f64 {
        // u1 must be strictly positive for ln().
        let u1 = self.next_f64().max(f64::MIN_POSITIVE);
        let u2 = self.next_f64();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }

    /// Normal, clamped to `[lo, hi]`.
    pub fn normal_clamped(&mut self, mean: f64, std: f64, lo: f64, hi: f64) -> f64 {
        (mean + self.next_normal() * std).clamp(lo, hi)
    }

    /// True with probability `p`.
    pub fn chance(&mut self, p: f64) -> bool {
        if p <= 0.0 {
            return false;
        }
        if p >= 1.0 {
            return true;
        }
        self.next_f64() < p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_stream() {
        let mut a = Rng::from_seed(42);
        let mut b = Rng::from_seed(42);
        for _ in 0..1000 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn different_seeds_diverge_immediately() {
        // SplitMix64 seeding is what makes this true.
        let mut a = Rng::from_seed(1);
        let mut b = Rng::from_seed(2);
        assert_ne!(a.next_u64(), b.next_u64());
    }

    #[test]
    fn next_f64_is_in_unit_interval() {
        let mut r = Rng::from_seed(7);
        for _ in 0..100_000 {
            let x = r.next_f64();
            assert!((0.0..1.0).contains(&x), "{x}");
        }
    }

    #[test]
    fn next_f64_is_roughly_uniform() {
        let mut r = Rng::from_seed(9);
        let mut buckets = [0u32; 10];
        for _ in 0..100_000 {
            buckets[(r.next_f64() * 10.0) as usize % 10] += 1;
        }
        for (i, n) in buckets.iter().enumerate() {
            assert!((9_000..11_000).contains(n), "bucket {i} had {n}");
        }
    }

    #[test]
    fn range_f64_stays_in_bounds() {
        let mut r = Rng::from_seed(3);
        for _ in 0..10_000 {
            let x = r.range_f64(-4.0, 7.5);
            assert!((-4.0..7.5).contains(&x), "{x}");
        }
        assert_eq!(r.range_f64(5.0, 5.0), 5.0);
        assert_eq!(r.range_f64(5.0, 1.0), 5.0, "inverted range yields lo");
    }

    #[test]
    fn range_i32_covers_the_span_and_nothing_else() {
        let mut r = Rng::from_seed(11);
        let mut seen = [false; 5];
        for _ in 0..10_000 {
            let x = r.range_i32(-2, 3);
            assert!((-2..3).contains(&x), "{x}");
            seen[(x + 2) as usize] = true;
        }
        assert!(
            seen.iter().all(|s| *s),
            "every value in the span must occur"
        );
        assert_eq!(r.range_i32(4, 4), 4);
    }

    #[test]
    fn normal_has_the_right_moments() {
        let mut r = Rng::from_seed(1234);
        let n = 200_000;
        let mut sum = 0.0;
        let mut sq = 0.0;
        for _ in 0..n {
            let x = r.next_normal();
            sum += x;
            sq += x * x;
        }
        let mean = sum / n as f64;
        let var = sq / n as f64 - mean * mean;
        assert!(mean.abs() < 0.02, "mean {mean}");
        assert!((var - 1.0).abs() < 0.03, "variance {var}");
    }

    #[test]
    fn normal_clamped_respects_bounds() {
        let mut r = Rng::from_seed(5);
        for _ in 0..10_000 {
            let x = r.normal_clamped(0.0, 100.0, -1.0, 1.0);
            assert!((-1.0..=1.0).contains(&x), "{x}");
        }
    }

    #[test]
    fn chance_extremes_are_exact() {
        let mut r = Rng::from_seed(2);
        for _ in 0..1000 {
            assert!(!r.chance(0.0));
            assert!(r.chance(1.0));
        }
    }

    #[test]
    fn chance_matches_the_requested_rate() {
        let mut r = Rng::from_seed(99);
        let hits = (0..100_000).filter(|_| r.chance(0.25)).count();
        assert!((23_000..27_000).contains(&hits), "{hits}");
    }

    #[test]
    fn low_bits_are_not_degenerate() {
        // The `**` scrambler exists for exactly this: `% small_n` must not cycle.
        let mut r = Rng::from_seed(1);
        let mut run = 0;
        let mut max_run = 0;
        let mut last = u64::MAX;
        for _ in 0..10_000 {
            let v = r.next_u64() % 2;
            if v == last {
                run += 1;
                max_run = max_run.max(run);
            } else {
                run = 0;
            }
            last = v;
        }
        assert!(max_run < 25, "runs of identical low bits: {max_run}");
    }
}
