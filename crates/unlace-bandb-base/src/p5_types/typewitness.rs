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

/// A reading one vote can take of a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reading {
    /// Two's-complement signed integer.
    Signed,
    /// Unsigned integer.
    Unsigned,
    /// IEEE float of the variable's width.
    Float,
}

/// The value of the float of `bytes` bytes whose bit pattern is the low bits of
/// `v`. Only 4- and 8-byte floats exist; other widths give `None`.
pub(crate) fn float_value(v: u64, bytes: u32) -> Option<f64> {
    match bytes {
        4 => Some(f64::from(f32::from_bits(v as u32))),
        8 => Some(f64::from_bits(v)),
        _ => None,
    }
}

/// A witness for a float reading against a signed integer reading of a
/// `bits`-wide variable: the first candidate whose float value differs from its
/// signed integer value. Zero agrees with itself; one does not, since the bit
/// pattern one is a tiny denormal float.
pub(crate) fn float_witness(bits: u32) -> Option<u64> {
    find_witness(bits, |v, bits| {
        float_value(v, bits / 8).is_some_and(|f| f != signed_value(v, bits) as f64)
    })
}

/// A value that reads one way as `chosen` and another as `rejected`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Counterexample {
    /// The witness value, in the low `width_bits` bits.
    pub(crate) value: u64,
    /// The width of the variable in bits.
    pub(crate) width_bits: u32,
    /// The reading the vote chose.
    pub(crate) chosen: Reading,
    /// The reading the vote rejected.
    pub(crate) rejected: Reading,
}

/// The witness separating `chosen` from `rejected` at `bits`, or `None` when
/// the pair has no witness here: a signed against an unsigned reading uses the
/// sign-bit search, and a float against an integer reading uses the float search.
/// Two readings of the same kind have no witness.
pub(crate) fn counterexample(
    bits: u32,
    chosen: Reading,
    rejected: Reading,
) -> Option<Counterexample> {
    let value = match (chosen, rejected) {
        (Reading::Signed, Reading::Unsigned) | (Reading::Unsigned, Reading::Signed) => {
            signedness_witness(bits)
        }
        (Reading::Float, Reading::Signed | Reading::Unsigned)
        | (Reading::Signed | Reading::Unsigned, Reading::Float) => float_witness(bits),
        _ => None,
    }?;
    Some(Counterexample {
        value,
        width_bits: bits.clamp(1, 64),
        chosen,
        rejected,
    })
}

crate::unlace_flag!(
    /// (unlace `typewitness`) Print the witness that separates the two readings an
    /// ambiguous type vote weighed (signed against unsigned, or float against
    /// integer) as a comment above the declaration. Default off.
    TypeWitness,
    "typewitness",
    "Witness comments above ambiguous declarations",
    unset: false,
    shipped: false
);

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
    fn float_value_reads_bit_patterns() {
        assert_eq!(float_value(0x3f80_0000, 4), Some(1.0));
        assert_eq!(float_value(0x3ff0_0000_0000_0000, 8), Some(1.0));
        assert_eq!(float_value(0, 2), None);
    }

    #[test]
    fn float_witness_is_the_first_disagreeing_edge() {
        assert_eq!(float_witness(32), Some(1));
        assert_eq!(float_witness(64), Some(1));
        assert_eq!(float_witness(8), None);
    }

    #[test]
    fn counterexample_pairs() {
        let c = counterexample(8, Reading::Signed, Reading::Unsigned).expect("sign witness");
        assert_eq!(c.value, 0x80);
        assert_eq!(c.width_bits, 8);
        assert_eq!(c.chosen, Reading::Signed);
        assert_eq!(c.rejected, Reading::Unsigned);
        let f = counterexample(32, Reading::Float, Reading::Signed).expect("float witness");
        assert_eq!(f.value, 1);
        assert_eq!(
            counterexample(32, Reading::Signed, Reading::Float).map(|c| c.value),
            Some(1)
        );
        assert_eq!(counterexample(32, Reading::Signed, Reading::Signed), None);
        assert_eq!(counterexample(16, Reading::Float, Reading::Signed), None);
    }

    #[test]
    fn signedness_witness_readings_disagree() {
        let w = signedness_witness(32).expect("a 32-bit witness exists");
        assert_eq!(signed_value(w, 32), i32::MIN as i64);
        assert_ne!(w, 0);
    }
}
