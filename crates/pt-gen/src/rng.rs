//! A small seeded random number generator whose output depends only on the seed.
//!
//! Only IEEE basic operations (`+ - * /`, `sqrt`, rounding) are used on floats, never
//! the platform's `exp`/`ln`/`cos`, so a seed gives the same numbers on every platform.

/// SplitMix64: fast, tiny, and good enough to shape test data.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    /// A generator for a separate stream, so adding draws to one part of the model
    /// doesn't shift the numbers another part sees.
    pub fn fork(&self, salt: u64) -> Rng {
        let mut r = Rng(self.0 ^ salt.wrapping_mul(0xA076_1D64_78BD_642F));
        r.next_u64();
        r
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }

    /// Uniform in `0..n`; `n` must not be 0.
    pub fn below(&mut self, n: usize) -> usize {
        debug_assert!(n > 0);
        ((u128::from(self.next_u64()) * n as u128) >> 64) as usize
    }

    pub fn range(&mut self, lo: usize, hi_inclusive: usize) -> usize {
        lo + self.below(hi_inclusive - lo + 1)
    }

    pub fn chance(&mut self, p: f64) -> bool {
        self.f64() < p
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// Approximately normal (Irwin-Hall: the sum of 12 uniforms), cut off at 6 sigma.
    pub fn normal(&mut self, mean: f64, sd: f64) -> f64 {
        let sum: f64 = (0..12).map(|_| self.f64()).sum();
        mean + sd * (sum - 6.0)
    }

    /// Log-normal with the given median: most values near it, a long tail above.
    pub fn lognormal(&mut self, median: f64, sigma: f64) -> f64 {
        median * exp(sigma * self.normal(0.0, 1.0))
    }

    /// A uniform factor in `[1 - spread, 1 + spread]`.
    pub fn jitter(&mut self, spread: f64) -> f64 {
        1.0 - spread + 2.0 * spread * self.f64()
    }

    /// An index into a list ordered from most to least popular, so low indices come up
    /// far more often: the first fraction `f` of the list gets `f^(1/3)` of the picks
    /// (the first tenth gets almost half).
    pub fn popular_index(&mut self, len: usize) -> usize {
        let u = self.f64();
        ((len as f64 * u * u * u) as usize).min(len - 1)
    }
}

/// `e^x` from basic float operations only, accurate to about 1e-15 relative for the
/// small arguments used here.
pub fn exp(x: f64) -> f64 {
    const LN2: f64 = std::f64::consts::LN_2;
    let x = x.clamp(-700.0, 700.0);
    let n = (x / LN2).round();
    let r = x - n * LN2;
    // Taylor series for e^r with |r| <= ln(2)/2.
    let mut term = 1.0;
    let mut sum = 1.0;
    for k in 1..=20 {
        term *= r / f64::from(k);
        sum += term;
    }
    sum * f64::from_bits(((n as i64 + 1023) as u64) << 52)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_numbers() {
        let (mut a, mut b) = (Rng::new(7), Rng::new(7));
        for _ in 0..100 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
        assert_ne!(Rng::new(7).next_u64(), Rng::new(8).next_u64());
        assert_ne!(
            Rng::new(7).fork(1).next_u64(),
            Rng::new(7).fork(2).next_u64()
        );
    }

    #[test]
    fn exp_matches_std() {
        for i in -400..=400 {
            let x = f64::from(i) / 40.0;
            let rel = (exp(x) - x.exp()).abs() / x.exp();
            assert!(rel < 1e-13, "exp({x}) off by {rel}");
        }
    }

    #[test]
    fn ranges_hold() {
        let mut r = Rng::new(1);
        for _ in 0..10_000 {
            assert!(r.f64() < 1.0);
            assert!(r.below(3) < 3);
            assert!((5..=9).contains(&r.range(5, 9)));
            assert!(r.popular_index(10) < 10);
            let n = r.normal(0.0, 1.0);
            assert!((-6.0..=6.0).contains(&n));
        }
    }
}
