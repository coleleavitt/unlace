//! (unlace #1285) Source rank for a load-time function prototype.
//!
//! A prototype parked on a function comes from a source of known trust: a DWARF or
//! C++ debug signature (`DebugInfo`), or a by-name or address-keyed signature table
//! (`Library`). Without the option every merge is slot by slot whatever the source
//! (`protomerge::merge`), so a weaker source can reshape a stronger one. With
//! `option protorank on` the merge follows the rank: a better source takes the shape
//! of the prototype, a worse one only fills the slots the better one leaves unknown,
//! and equal sources merge as before. A prototype parked without a rank (a callee's
//! recovered types, a console `--assert`) forgets the old rank, so the next merge
//! falls back to the slot merge. Origin: original unlace `signature.rs` (`SignatureRank`).
//!
//! Shipped off: the rank order is a judgement call (a DWARF signature with fewer
//! parameters replacing a table with more is not always right), and with the option
//! off no rank is consulted, so output is unchanged.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::rc::Rc;

use crate::database::SymbolId;
use crate::dtype::{Datatype, type_metatype};
use crate::fspec::PrototypePieces;

crate::unlace_flag!(
    /// The `protorank on|off` ArchOption (source-ranked load-time prototype merges).
    ProtoRankMerge,
    "protorank",
    "Source-ranked load-time prototype merges",
    unset: false,
    shipped: false
);

/// Where a parked prototype came from, lowest trust first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtoRank {
    CallSite,
    CalleeBody,
    Library,
    DebugInfo,
    User,
}

/// The slot merge of two same-shape prototypes (`protomerge::merge`, passed in because
/// that pass owns it).
pub type SlotMerge = fn(&PrototypePieces, PrototypePieces) -> PrototypePieces;

/// The rank each function's parked prototype was merged at, per symbol. Architecture
/// table: a prototype set without a rank is forgotten here.
#[derive(Default)]
pub struct ProtoRanks {
    by_symbol: BTreeMap<SymbolId, ProtoRank>,
}

impl ProtoRanks {
    /// The rank the function's parked prototype carries, if one was recorded.
    pub fn rank_of(&self, sid: SymbolId) -> Option<ProtoRank> {
        self.by_symbol.get(&sid).copied()
    }

    /// Record the rank of the function's parked prototype.
    pub fn set_rank(&mut self, sid: SymbolId, rank: ProtoRank) {
        self.by_symbol.insert(sid, rank);
    }

    /// Forget the rank of a prototype that was parked without one.
    pub fn forget(&mut self, sid: SymbolId) {
        self.by_symbol.remove(&sid);
    }
}

crate::unlace_arch_table!(ProtoRanks);

/// How much a type says about a value, as `protomerge::type_score` reads it.
fn slot_score(dt: &Datatype) -> i32 {
    use type_metatype::*;
    match dt.get_metatype() {
        TYPE_UNKNOWN | TYPE_VOID => 0,
        TYPE_INT | TYPE_UINT => 1,
        _ => 2,
    }
}

/// Merge `new` (from `new_rank`) into `old` (from `old_rank`): the rank and prototype
/// that result. A better rank takes the shape, a worse one only fills unknown slots,
/// equal ranks merge through `equal`; two call-site guesses of different arity keep
/// the smaller arity.
pub fn merge_by_rank(
    old_rank: ProtoRank,
    old: &PrototypePieces,
    new_rank: ProtoRank,
    new: PrototypePieces,
    equal: SlotMerge,
) -> (ProtoRank, PrototypePieces) {
    match new_rank.cmp(&old_rank) {
        Ordering::Greater => (new_rank, new),
        Ordering::Equal
            if old_rank == ProtoRank::CallSite && old.intypes.len() != new.intypes.len() =>
        {
            (old_rank, merge_smaller_arity(old, new, equal))
        }
        Ordering::Equal => (old_rank, equal(old, new)),
        Ordering::Less => (old_rank, fill_unknown(old, &new)),
    }
}

/// The first `n` argument slots of `p`, its return type and the rest kept.
fn truncate_args(p: &PrototypePieces, n: usize) -> PrototypePieces {
    PrototypePieces {
        intypes: p.intypes.iter().take(n).cloned().collect(),
        innames: p.innames.iter().take(n).cloned().collect(),
        ..p.clone()
    }
}

/// Two call-site guesses of different arity: the smaller arity, merged slot by slot.
fn merge_smaller_arity(
    old: &PrototypePieces,
    new: PrototypePieces,
    equal: SlotMerge,
) -> PrototypePieces {
    let n = old.intypes.len().min(new.intypes.len());
    equal(&truncate_args(old, n), truncate_args(&new, n))
}

/// A worse source fills only the slots `old` leaves unknown (an undefined or void type of
/// the same size, an empty name, an open return type). It never changes the shape.
fn fill_unknown(old: &PrototypePieces, new: &PrototypePieces) -> PrototypePieces {
    let same_shape =
        old.intypes.len() == new.intypes.len() && old.first_var_arg_slot == new.first_var_arg_slot;
    if !same_shape {
        return old.clone();
    }
    let intypes = old
        .intypes
        .iter()
        .zip(&new.intypes)
        .map(|(a, b)| {
            if slot_score(a) == 0 && a.get_size() == b.get_size() {
                Rc::clone(b)
            } else {
                Rc::clone(a)
            }
        })
        .collect();
    let innames = old
        .innames
        .iter()
        .enumerate()
        .map(|(i, n)| {
            if n.is_empty() {
                new.innames.get(i).cloned().unwrap_or_default()
            } else {
                n.clone()
            }
        })
        .collect();
    // An explicit `void` return from the better-ranked source is a fact, not a gap.
    let outtype = match &old.outtype {
        Some(t) if slot_score(t) > 0 || t.get_metatype() == type_metatype::TYPE_VOID => {
            Some(Rc::clone(t))
        }
        _ => new.outtype.clone().or_else(|| old.outtype.clone()),
    };
    PrototypePieces {
        intypes,
        innames,
        outtype,
        ..old.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(size: i32, meta: type_metatype) -> Rc<Datatype> {
        Rc::new(Datatype::new(size, meta))
    }

    fn pieces(intypes: Vec<Rc<Datatype>>, innames: &[&str]) -> PrototypePieces {
        PrototypePieces {
            name: "f".into(),
            intypes,
            innames: innames.iter().map(|s| s.to_string()).collect(),
            first_var_arg_slot: -1,
            ..Default::default()
        }
    }

    fn keep_new(_old: &PrototypePieces, new: PrototypePieces) -> PrototypePieces {
        new
    }

    #[test]
    fn ranks_are_ordered_user_highest() {
        assert!(ProtoRank::User > ProtoRank::DebugInfo);
        assert!(ProtoRank::DebugInfo > ProtoRank::Library);
        assert!(ProtoRank::Library > ProtoRank::CalleeBody);
        assert!(ProtoRank::CalleeBody > ProtoRank::CallSite);
    }

    #[test]
    fn better_rank_takes_the_shape() {
        let old = pieces(
            vec![
                dt(4, type_metatype::TYPE_INT),
                dt(4, type_metatype::TYPE_INT),
            ],
            &["a", "b"],
        );
        let new = pieces(vec![dt(8, type_metatype::TYPE_PTR)], &["p"]);
        let (rank, m) = merge_by_rank(
            ProtoRank::Library,
            &old,
            ProtoRank::DebugInfo,
            new,
            keep_new,
        );
        assert_eq!(rank, ProtoRank::DebugInfo);
        assert_eq!(m.intypes.len(), 1);
        assert_eq!(m.innames, vec!["p"]);
    }

    #[test]
    fn worse_rank_fills_only_unknown_slots() {
        let old = pieces(
            vec![
                dt(8, type_metatype::TYPE_FLOAT),
                dt(4, type_metatype::TYPE_UNKNOWN),
            ],
            &["x", ""],
        );
        let mut new = pieces(
            vec![
                dt(8, type_metatype::TYPE_PTR),
                dt(4, type_metatype::TYPE_INT),
            ],
            &["p", "n"],
        );
        new.outtype = Some(dt(4, type_metatype::TYPE_INT));
        let (rank, m) = merge_by_rank(
            ProtoRank::DebugInfo,
            &old,
            ProtoRank::Library,
            new,
            keep_new,
        );
        assert_eq!(rank, ProtoRank::DebugInfo);
        assert_eq!(m.intypes[0].get_metatype(), type_metatype::TYPE_FLOAT);
        assert_eq!(m.intypes[1].get_metatype(), type_metatype::TYPE_INT);
        assert_eq!(m.innames, vec!["x", "n"]);
        assert!(m.outtype.is_some());
    }

    #[test]
    fn worse_rank_never_changes_the_arity() {
        let old = pieces(vec![dt(4, type_metatype::TYPE_INT)], &["a"]);
        let new = pieces(
            vec![
                dt(4, type_metatype::TYPE_INT),
                dt(4, type_metatype::TYPE_INT),
            ],
            &["b", "c"],
        );
        let (rank, m) = merge_by_rank(
            ProtoRank::DebugInfo,
            &old,
            ProtoRank::Library,
            new,
            keep_new,
        );
        assert_eq!(rank, ProtoRank::DebugInfo);
        assert_eq!(m.intypes.len(), 1);
        assert_eq!(m.innames, vec!["a"]);
    }

    #[test]
    fn equal_call_site_guesses_keep_the_smaller_arity() {
        let old = pieces(
            vec![
                dt(4, type_metatype::TYPE_INT),
                dt(4, type_metatype::TYPE_INT),
            ],
            &["a", "b"],
        );
        let new = pieces(vec![dt(4, type_metatype::TYPE_INT)], &["c"]);
        let (rank, m) = merge_by_rank(
            ProtoRank::CallSite,
            &old,
            ProtoRank::CallSite,
            new,
            keep_new,
        );
        assert_eq!(rank, ProtoRank::CallSite);
        assert_eq!(m.intypes.len(), 1);
        assert_eq!(m.innames, vec!["c"]);
    }

    #[test]
    fn equal_ranks_defer_to_the_slot_merge() {
        let old = pieces(vec![dt(8, type_metatype::TYPE_FLOAT)], &["x"]);
        let new = pieces(vec![dt(8, type_metatype::TYPE_UINT)], &[""]);
        let (rank, m) = merge_by_rank(ProtoRank::Library, &old, ProtoRank::Library, new, keep_new);
        assert_eq!(rank, ProtoRank::Library);
        assert_eq!(m.intypes[0].get_metatype(), type_metatype::TYPE_UINT);
    }

    #[test]
    fn ranks_table_records_and_forgets() {
        let mut t = ProtoRanks::default();
        let sid = SymbolId::default();
        assert_eq!(t.rank_of(sid), None);
        t.set_rank(sid, ProtoRank::Library);
        assert_eq!(t.rank_of(sid), Some(ProtoRank::Library));
        t.forget(sid);
        assert_eq!(t.rank_of(sid), None);
    }
}
