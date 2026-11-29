//! (unlace #1276, from the archived Rocq `KnownBits.v`) The known-bits value domain: an abstract
//! value is a pair of masks, `zero` (bits known to be 0) and `one` (bits known to be 1). The
//! non-zero mask (`nzm`, `calc_nz_mask`) is the `!zero` half of this domain; this module adds the
//! known-one half and the transfers. `and`, `or` and `xor` are exact per bit, so each result is
//! the best abstraction of the operation. `shl` by a constant is exact too. `add` and `sub` use
//! the tristate-number transfer (carries through the sum of the unknown masks): sound, exact when
//! both inputs are constants, and a bit stays known below the first position where an unknown
//! carry can reach. Nothing reads this domain yet; the tests below check these transfers, so a
//! later pass can use them behind an option.

use unlace_base::address::calc_mask;

/// An abstract value of `size` bytes: `zero` has a bit set where the value is known 0, `one`
/// where it is known 1. The two masks never overlap; a bit in neither is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownBits {
    pub zero: u64,
    pub one: u64,
}

impl KnownBits {
    /// Every bit unknown (the top of the domain).
    pub fn unknown() -> Self {
        KnownBits { zero: 0, one: 0 }
    }

    /// The exact value `v` truncated to `size` bytes.
    pub fn constant(v: u64, size: i32) -> Self {
        let m = calc_mask(size);
        KnownBits {
            zero: !v & m,
            one: v & m,
        }
    }

    /// The known-bits view of a value whose non-zero mask is `nz`: a bit outside `nz` is known
    /// zero, every other bit is unknown. This is how a varnode's `nzm` enters the transfers.
    pub fn from_nz_mask(nz: u64, size: i32) -> KnownBits {
        KnownBits {
            zero: !nz & calc_mask(size),
            one: 0,
        }
    }

    /// Possibly-one bits: the `nzm` view of this value.
    pub fn nz_mask(&self, size: i32) -> u64 {
        !self.zero & calc_mask(size)
    }

    /// True when every bit is known, and so `value` is the single concrete value.
    pub fn is_constant(&self, size: i32) -> bool {
        (self.zero | self.one) & calc_mask(size) == calc_mask(size)
    }

    /// Whether the concrete value `v` is a member of this abstract value.
    pub fn contains(&self, v: u64) -> bool {
        v & self.zero == 0 && v & self.one == self.one
    }

    /// `a & b`: a result bit is known 0 when either input's bit is known 0, known 1 when both are.
    pub fn and(self, other: KnownBits) -> KnownBits {
        KnownBits {
            zero: self.zero | other.zero,
            one: self.one & other.one,
        }
    }

    /// `a | b`: a result bit is known 1 when either input's bit is known 1, known 0 when both are.
    pub fn or(self, other: KnownBits) -> KnownBits {
        KnownBits {
            zero: self.zero & other.zero,
            one: self.one | other.one,
        }
    }

    /// `a ^ b`: a result bit is known only when both input bits are known.
    pub fn xor(self, other: KnownBits) -> KnownBits {
        KnownBits {
            zero: (self.zero & other.zero) | (self.one & other.one),
            one: (self.zero & other.one) | (self.one & other.zero),
        }
    }

    /// `a << k` for a constant `k`: the vacated low bits are known 0 and the rest shift up.
    pub fn shl(self, k: u32) -> KnownBits {
        if k >= 64 {
            return KnownBits {
                zero: u64::MAX,
                one: 0,
            };
        }
        KnownBits {
            zero: (self.zero << k) | ((1u64 << k) - 1),
            one: self.one << k,
        }
    }

    /// `a + b` over `size` bytes: the tristate-number transfer. Every unknown bit of either
    /// input makes the sum's unknown mask, and the carry chain through those masks decides how
    /// far the unknown spreads, so a bit stays known below the first possible carry. Sound.
    pub fn add(self, other: KnownBits, size: i32) -> KnownBits {
        let m = calc_mask(size);
        let (av, am) = (self.one & m, !(self.zero | self.one) & m);
        let (bv, bm) = (other.one & m, !(other.zero | other.one) & m);
        let sv = av.wrapping_add(bv);
        let sm = am.wrapping_add(bm);
        let sigma = sm.wrapping_add(sv);
        let mu = (sigma ^ sv) | am | bm;
        Self::from_value_and_unknown(sv, mu, m)
    }

    /// `a - b` over `size` bytes: the same transfer as `add`, with the borrow chain in place of
    /// the carry chain. Sound, and exact when both inputs are constants.
    pub fn sub(self, other: KnownBits, size: i32) -> KnownBits {
        let m = calc_mask(size);
        let (av, am) = (self.one & m, !(self.zero | self.one) & m);
        let (bv, bm) = (other.one & m, !(other.zero | other.one) & m);
        let dv = av.wrapping_sub(bv);
        let alpha = dv.wrapping_add(am);
        let beta = dv.wrapping_sub(bm);
        let mu = (alpha ^ beta) | am | bm;
        Self::from_value_and_unknown(dv, mu, m)
    }

    /// Pack a value and an unknown mask into the two-mask form, restricted to `m`.
    fn from_value_and_unknown(value: u64, unknown: u64, m: u64) -> KnownBits {
        let unknown = unknown & m;
        let one = value & m & !unknown;
        KnownBits {
            zero: m & !value & !unknown,
            one,
        }
    }
}

#[cfg(test)]
mod tests;
