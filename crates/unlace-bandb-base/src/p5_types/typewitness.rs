//! (unlace `typewitness`) A concrete value that separates two readings of an
//! ambiguous type choice.
//!
//! A type vote can read one variable two ways, for example signed and unsigned.
//! The witness is the value on which the two readings disagree, so the trace
//! can show why the choice matters. [`find_witness`] scans a fixed list of edge
//! values for the given width, smallest first, and returns the first one where
//! the caller's predicate holds. The list is zero, one, the sign bit and its
//! neighbours, and all ones, so the scan is deterministic and finite. Nothing
//! here changes output: callers only print the witness.

/// Mask of the low `bits` bits, for `bits` in 1..=64.
pub(crate) fn mask(bits: u32) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

/// The edge values scanned for a `bits`-wide value, in scan order, without
/// repeats. `bits` must be in 1..=64.
pub(crate) fn candidates(bits: u32) -> Vec<u64> {
    let m = mask(bits);
    let sign = 1u64 << (bits - 1);
    let mut out: Vec<u64> = Vec::with_capacity(6);
    for raw in [0, 1, sign - 1, sign, sign + 1, m] {
        let v = raw & m;
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// The value of the low `bits` bits of `v`, read as a two's-complement signed
/// integer. `bits` must be in 1..=64.
pub(crate) fn signed_value(v: u64, bits: u32) -> i64 {
    let shift = 64 - bits;
    ((v << shift) as i64) >> shift
}

/// The first candidate value of a `bits`-wide variable for which `differs`
/// holds. `bits` is clamped to 1..=64.
pub(crate) fn find_witness(bits: u32, differs: impl Fn(u64, u32) -> bool) -> Option<u64> {
    let bits = bits.clamp(1, 64);
    candidates(bits).into_iter().find(|&v| differs(v, bits))
}

/// A witness for a signed versus unsigned reading of a `bits`-wide variable.
///
/// The two readings order the value against one: the signed reading says it is
/// below one exactly when it is negative, the unsigned reading exactly when it
/// is zero. They disagree on any negative value that is not zero, so the first
/// candidate that separates them is the sign bit. The search is kept rather than
/// hard-coded so that the predicate, not the sign-bit shortcut, is what a future
/// reading is checked against.
pub(crate) fn signedness_witness(bits: u32) -> Option<u64> {
    find_witness(bits, |v, bits| (signed_value(v, bits) < 1) != (v < 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_covers_the_width() {
        assert_eq!(mask(1), 1);
        assert_eq!(mask(8), 0xff);
        assert_eq!(mask(32), 0xffff_ffff);
        assert_eq!(mask(64), u64::MAX);
    }

    #[test]
    fn candidates_are_deduplicated_and_in_range() {
        assert_eq!(candidates(1), vec![0, 1]);
        assert_eq!(candidates(8), vec![0, 1, 0x7f, 0x80, 0x81, 0xff]);
        assert_eq!(
            candidates(64),
            vec![
                0,
                1,
                (1u64 << 63) - 1,
                1u64 << 63,
                (1u64 << 63) + 1,
                u64::MAX
            ]
        );
    }

    #[test]
    fn signed_value_sign_extends() {
        assert_eq!(signed_value(0xff, 8), -1);
        assert_eq!(signed_value(0x80, 8), -128);
        assert_eq!(signed_value(0x7f, 8), 127);
        assert_eq!(signed_value(u64::MAX, 64), -1);
    }

    #[test]
    fn find_witness_returns_first_match_in_scan_order() {
        assert_eq!(find_witness(8, |v, _| v >= 0x80), Some(0x80));
        assert_eq!(find_witness(8, |v, _| v == 0xff), Some(0xff));
        assert_eq!(find_witness(8, |_, _| false), None);
    }

    #[test]
    fn find_witness_clamps_width() {
        assert_eq!(find_witness(0, |v, b| b == 1 && v == 1), Some(1));
        assert_eq!(find_witness(200, |v, _| v == u64::MAX), Some(u64::MAX));
    }

    #[test]
    fn signedness_witness_is_the_sign_bit() {
        for bytes in 1..=8u32 {
            let bits = bytes * 8;
            assert_eq!(signedness_witness(bits), Some(1u64 << (bits - 1)));
        }
    }

    #[test]
    fn signedness_witness_readings_disagree() {
        let w = signedness_witness(32).expect("a 32-bit witness exists");
        assert_eq!(signed_value(w, 32), i32::MIN as i64);
        assert_ne!(w, 0);
    }
}
