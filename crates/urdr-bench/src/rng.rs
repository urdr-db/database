//! The seeded random number generator shared by the data generators.

/// SplitMix64: small, fast and fully determined by its seed, so generated
/// documents are identical on every platform.
#[derive(Debug, Clone)]
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n` (0 when `n` is 0).
    pub(crate) fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            ((u128::from(self.next()) * u128::from(n)) >> 64) as u64
        }
    }

    /// A number in `lo..=hi`.
    pub(crate) fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    pub(crate) fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }

    pub(crate) fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u64) as usize]
    }

    /// Fisher-Yates shuffle.
    pub(crate) fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            v.swap(i, j);
        }
    }
}

/// Draws the indexes `0..n` in a random order, then starts over with a new
/// order. Every full round uses each index exactly once, so the mix of the
/// output matches the mix of the input closely even for small outputs.
#[derive(Debug, Clone)]
pub(crate) struct Bag {
    order: Vec<usize>,
    next: usize,
}

impl Bag {
    pub(crate) fn new(n: usize) -> Self {
        Self {
            order: (0..n).collect(),
            next: n,
        }
    }

    /// The next index. Panics never: an empty bag always returns 0, and
    /// callers only build bags over non-empty lists.
    pub(crate) fn draw(&mut self, rng: &mut Rng) -> usize {
        if self.order.is_empty() {
            return 0;
        }
        if self.next == self.order.len() {
            rng.shuffle(&mut self.order);
            self.next = 0;
        }
        self.next += 1;
        self.order[self.next - 1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bag_uses_every_index_once_per_round() {
        let mut rng = Rng(7);
        let mut bag = Bag::new(5);
        for _ in 0..3 {
            let mut seen: Vec<usize> = (0..5).map(|_| bag.draw(&mut rng)).collect();
            seen.sort_unstable();
            assert_eq!(seen, vec![0, 1, 2, 3, 4]);
        }
    }
}
