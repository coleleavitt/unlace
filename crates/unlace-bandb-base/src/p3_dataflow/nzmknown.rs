//! (unlace `nzmknown`) Known-bits refinement of the non-zero masks that `calc_nz_mask` computes.
//!
//! With the option on, `ActionNonzeroMask` intersects each integer add, subtract, and, or, xor and
//! constant left shift mask with the known-bits transfer over its inputs. The transfers live in
//! `substrate/knownbits.rs` and the intersection in `op.rs` (`refine_nz_mask`). Off by default: the
//! masks only shrink, so rules that read them may fold more, and that has not been measured on a
//! corpus yet.

crate::unlace_flag!(
    /// (unlace `nzmknown`) Refine the non-zero masks of add, subtract, bitwise and constant-shift
    /// ops by known-bits transfers.
    NzmKnown,
    "nzmknown",
    "Known-bits non-zero masks",
    unset: false,
    shipped: false
);

#[cfg(test)]
mod tests;
