//! (unlace) Merge the two 4-byte halves of a register pair into one 8-byte value
//! (option `registerpairs`, P6, issue #1170).
//!
//! A 64-bit value held in two 4-byte registers is `PIECE(hi, lo)`. Each half is
//! a partial piece of the 8-byte value, and the default merge rejects two
//! partial pieces ([`crate::merge`]'s `merge_test_required`). With the option
//! on, the two halves of a `PIECE` whose output is 8 bytes may merge, and the
//! existing piece-group merge combines them. The option ships off until a run
//! shows which functions it changes.

use unlace_base::types::int4;

crate::unlace_flag!(
    /// (unlace) Merge the two 4-byte halves of a register pair into one 8-byte
    /// value (option `registerpairs`). See [`crate::registerpairs`].
    RegisterPairs,
    "registerpairs",
    "register-pair whole-value merge",
    unset: false,
    shipped: false
);

/// Whether `lo` and `hi` are 4-byte halves and `out` is the 8-byte value they
/// form in a `PIECE`.
pub fn is_pair_sizes(lo: int4, hi: int4, out: int4) -> bool {
    lo == 4 && hi == 4 && out == 8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_words_make_an_eight_byte_value() {
        assert!(is_pair_sizes(4, 4, 8));
    }

    #[test]
    fn other_sizes_are_refused() {
        assert!(!is_pair_sizes(4, 4, 4));
        assert!(!is_pair_sizes(2, 4, 8));
    }
}
