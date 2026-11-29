//! (unlace) Straighten two adjacent 4-byte stack words into one 8-byte hint
//! (option `straightenpairs`, P6).
//!
//! The stack-layout merge in [`crate::varmap`] sees one `RangeHint` per
//! word. Two aligned 4-byte scalar words that sit next to each other are kept
//! apart unless a later rule joins them. With the option on, such a pair
//! becomes one 8-byte `RangeHint` of unknown type, so a single 8-byte read
//! over the pair is no longer split across two symbols.
//!
//! The join is a reading, not a fact: nothing here checks that a use reads the
//! pair whole (Hex-Rays' `sub_4A4E50` does). The predicate below is therefore
//! deliberately narrow (aligned, scalar, unlocked, exactly two words) and the
//! option ships off until a run shows which functions it changes.

use unlace_base::error::UnlaceResult;
use unlace_base::types::{int4, intb};

use crate::dtype::{TypeFactory, type_metatype};
use crate::varmap::{RangeHint, RangeType};

crate::unlace_flag!(
    /// (unlace) Join two adjacent aligned 4-byte stack scalars into one 8-byte
    /// hint (option `straightenpairs`). See [`crate::straightenpairs`].
    StraightenPairs,
    "straightenpairs",
    "stack word-pair straightening",
    unset: false,
    shipped: false
);

/// The facts of one `RangeHint` that the join decision reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PairFacts {
    /// Signed stack offset of the word (C++ `sstart`).
    pub sstart: intb,
    /// Bytes in the word.
    pub size: int4,
    /// True for a `RangeType::Fixed` hint.
    pub fixed: bool,
    /// True when the word's data-type is locked.
    pub locked: bool,
    /// True when the word's metatype is unknown or a plain integer.
    pub scalar: bool,
}

/// Whether `lo` and `hi` are two aligned, unlocked, fixed 4-byte scalars
/// with `hi` directly above `lo`, and `lo` starts on an 8-byte boundary.
pub fn is_straightenable(lo: PairFacts, hi: PairFacts) -> bool {
    lo.fixed
        && hi.fixed
        && !lo.locked
        && !hi.locked
        && lo.scalar
        && hi.scalar
        && lo.size == 4
        && hi.size == 4
        && lo.sstart.rem_euclid(8) == 0
        && hi.sstart == lo.sstart.wrapping_add(4)
}

fn facts(h: &RangeHint) -> PairFacts {
    PairFacts {
        sstart: h.sstart,
        size: h.size,
        fixed: h.range_type == RangeType::Fixed,
        locked: h.is_type_lock(),
        scalar: matches!(
            h.type_.get_metatype(),
            type_metatype::TYPE_UNKNOWN | type_metatype::TYPE_INT
        ),
    }
}

/// The joined hint for `cur` and `next` when `on` is set and the pair is
/// straightenable ([`is_straightenable`]); `None` otherwise.
pub fn join(
    on: bool,
    cur: &RangeHint,
    next: &RangeHint,
    types: &dyn TypeFactory,
) -> UnlaceResult<Option<RangeHint>> {
    if !on || !is_straightenable(facts(cur), facts(next)) {
        return Ok(None);
    }
    let ct = types.get_base(8, type_metatype::TYPE_UNKNOWN)?;
    Ok(Some(RangeHint::new(
        cur.start,
        8,
        cur.sstart,
        ct,
        0,
        RangeType::Fixed,
        -1,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(sstart: intb) -> PairFacts {
        PairFacts {
            sstart,
            size: 4,
            fixed: true,
            locked: false,
            scalar: true,
        }
    }

    #[test]
    fn aligned_adjacent_words_join() {
        assert!(is_straightenable(word(-16), word(-12)));
        assert!(is_straightenable(word(0), word(4)));
    }

    #[test]
    fn misaligned_low_word_is_refused() {
        assert!(!is_straightenable(word(-14), word(-10)));
    }

    #[test]
    fn non_adjacent_words_are_refused() {
        assert!(!is_straightenable(word(-16), word(-8)));
        assert!(!is_straightenable(word(-12), word(-16)));
    }

    #[test]
    fn locked_nonscalar_or_wide_words_are_refused() {
        let mut locked = word(-16);
        locked.locked = true;
        assert!(!is_straightenable(locked, word(-12)));
        let mut aggregate = word(-16);
        aggregate.scalar = false;
        assert!(!is_straightenable(aggregate, word(-12)));
        let mut wide = word(-16);
        wide.size = 8;
        assert!(!is_straightenable(wide, word(-12)));
        let mut open = word(-16);
        open.fixed = false;
        assert!(!is_straightenable(open, word(-12)));
    }
}
