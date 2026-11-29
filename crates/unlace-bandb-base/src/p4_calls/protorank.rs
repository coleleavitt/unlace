//! (unlace #1285) Source rank for a merged function prototype.

//! Each prototype a function gets comes from a source of known trust: the user's
//! own declaration, debug info, a library table, the callee's body, or a call
//! site guess. The ranks are ordered, and merging follows the order: a better
//! source takes the shape of the prototype (arity, variadic slot), a worse one
//! only fills slots the better one left unknown, and equal sources merge slot by
//! slot through [`protomerge`]. Call-site guesses of equal rank keep the smaller
//! arity, since an argument no caller-side evidence agrees on is not a parameter.
//!
//! Origin: the original unlace `signature.rs` (`SignatureRank`, `merge`,
//! `merge_same_rank`, `merge_call_site_return`). This module is not wired into the
//! pipeline yet: whether main over-widens call-site prototypes is still to be
//! measured, so the caller decides when to store and merge ranks.

use std::rc::Rc;

use super::protomerge;
use crate::fspec::PrototypePieces;

/// Where a prototype came from, lowest trust first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProtoRank {
    CallSite,
    CalleeBody,
    Library,
    DebugInfo,
    User,
}

/// Merge `new` (from `new_rank`) into `old` (from `old_rank`) and return the
/// resulting rank and prototype.
pub fn merge_by_rank(
    old_rank: ProtoRank,
    old: &PrototypePieces,
    new_rank: ProtoRank,
    new: PrototypePieces,
) -> (ProtoRank, PrototypePieces) {
    match new_rank.cmp(&old_rank) {
        std::cmp::Ordering::Greater => (new_rank, new),
        std::cmp::Ordering::Equal
            if old_rank == ProtoRank::CallSite && old.intypes.len() != new.intypes.len() =>
        {
            (old_rank, merge_smaller_arity(old, new))
        }
        std::cmp::Ordering::Equal => (old_rank, protomerge::merge(old, new)),
        std::cmp::Ordering::Less => (old_rank, fill_unknown(old, &new)),
    }
}

/// The first `n` argument slots of `p`, its return type and names kept.
fn truncate_args(p: &PrototypePieces, n: usize) -> PrototypePieces {
    PrototypePieces {
        intypes: p.intypes.iter().take(n).cloned().collect(),
        innames: p.innames.iter().take(n).cloned().collect(),
        ..p.clone()
    }
}

/// Two call-site guesses of different arity: keep the smaller arity, merging the
/// slots both of them describe.
fn merge_smaller_arity(old: &PrototypePieces, new: PrototypePieces) -> PrototypePieces {
    let n = old.intypes.len().min(new.intypes.len());
    protomerge::merge(&truncate_args(old, n), truncate_args(&new, n))
}

/// A worse source fills only the slots `old` leaves unknown (an undefined type of
/// the same size, an empty name, an open return type). It never changes the
/// shape: a different arity or variadic slot leaves `old` untouched.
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
            if protomerge::type_score(a) == 0 && a.get_size() == b.get_size() {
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
    let outtype = match &old.outtype {
        Some(t) if protomerge::type_score(t) > 0 => Some(Rc::clone(t)),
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
    use crate::dtype::{Datatype, type_metatype};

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
        let (rank, m) = merge_by_rank(ProtoRank::CallSite, &old, ProtoRank::DebugInfo, new);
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
        let (rank, m) = merge_by_rank(ProtoRank::Library, &old, ProtoRank::CallSite, new);
        assert_eq!(rank, ProtoRank::Library);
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
        let (rank, m) = merge_by_rank(ProtoRank::DebugInfo, &old, ProtoRank::CallSite, new);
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
        let (rank, m) = merge_by_rank(ProtoRank::CallSite, &old, ProtoRank::CallSite, new);
        assert_eq!(rank, ProtoRank::CallSite);
        assert_eq!(m.intypes.len(), 1);
        assert_eq!(m.innames, vec!["c"]);
    }

    #[test]
    fn equal_library_ranks_merge_slot_by_slot() {
        let old = pieces(vec![dt(8, type_metatype::TYPE_FLOAT)], &["x"]);
        let new = pieces(vec![dt(8, type_metatype::TYPE_UINT)], &[""]);
        let (rank, m) = merge_by_rank(ProtoRank::Library, &old, ProtoRank::Library, new);
        assert_eq!(rank, ProtoRank::Library);
        assert_eq!(m.intypes[0].get_metatype(), type_metatype::TYPE_FLOAT);
        assert_eq!(m.innames, vec!["x"]);
    }
}
