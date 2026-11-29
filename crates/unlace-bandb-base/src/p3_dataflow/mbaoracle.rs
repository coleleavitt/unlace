//! Value fingerprints for MBA expressions, the key of the planned precomputed
//! simplest-form oracle (issue #1136). Equal functions always get equal
//! fingerprints, so a collision only costs an extra check; the oracle still
//! goes through the existing gates before any rewrite is accepted.

use super::mba::{Expr, MAX_LEAVES};

/// Fixed seed, so fingerprints are the same across runs and builds.
const PROBE_SEED: u64 = 0x9e37_79b9_7f4a_7c15;
/// Full-width probe points appended after the 0/1 points.
const PROBE_COUNT: usize = 16;

fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The value of `e` at every 0/1 point over `n` leaves, then at `PROBE_COUNT`
/// fixed full-width points, all masked to `mask`. Every leaf index in `e` must
/// be below `n`. Returns `None` past `MAX_LEAVES`, the widest set the oracle keys.
#[allow(dead_code)]
pub(crate) fn fingerprint(e: &Expr, n: usize, mask: u64) -> Option<Vec<u64>> {
    if n > MAX_LEAVES {
        return None;
    }
    let mut out = Vec::with_capacity((1usize << n) + PROBE_COUNT);
    for p in 0..(1usize << n) {
        let leaves: Vec<u64> = (0..n).map(|i| ((p >> i) & 1) as u64).collect();
        out.push(e.eval(&leaves, mask));
    }
    let mut state = PROBE_SEED;
    for _ in 0..PROBE_COUNT {
        let leaves: Vec<u64> = (0..n).map(|_| splitmix(&mut state) & mask).collect();
        out.push(e.eval(&leaves, mask));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(i: usize) -> Box<Expr> {
        Box::new(Expr::Leaf(i))
    }

    #[test]
    fn equal_functions_share_a_fingerprint() {
        let ab = Expr::Add(leaf(0), leaf(1));
        let ba = Expr::Add(leaf(1), leaf(0));
        assert_eq!(fingerprint(&ab, 2, u64::MAX), fingerprint(&ba, 2, u64::MAX));
    }

    #[test]
    fn carry_identity_has_the_same_fingerprint_as_the_sum() {
        // a + b == (a ^ b) + 2 * (a & b) for all a, b.
        let sum = Expr::Add(leaf(0), leaf(1));
        let mba = Expr::Add(
            Box::new(Expr::Xor(leaf(0), leaf(1))),
            Box::new(Expr::Mul(Box::new(Expr::And(leaf(0), leaf(1))), 2)),
        );
        assert_eq!(
            fingerprint(&sum, 2, u64::MAX),
            fingerprint(&mba, 2, u64::MAX)
        );
    }

    #[test]
    fn different_functions_differ() {
        let sum = Expr::Add(leaf(0), leaf(1));
        let xor = Expr::Xor(leaf(0), leaf(1));
        assert_ne!(
            fingerprint(&sum, 2, u64::MAX),
            fingerprint(&xor, 2, u64::MAX)
        );
    }

    #[test]
    fn length_is_points_plus_probes() {
        let e = Expr::Leaf(0);
        let fp = fingerprint(&e, 2, 0xff);
        assert_eq!(fp.map(|v| v.len()), Some(4 + PROBE_COUNT));
    }

    #[test]
    fn too_many_leaves_is_refused() {
        assert_eq!(fingerprint(&Expr::Leaf(0), MAX_LEAVES + 1, u64::MAX), None);
    }
}
