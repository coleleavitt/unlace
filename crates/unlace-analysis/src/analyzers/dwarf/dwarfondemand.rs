//! (unlace `dwarfondemand`) The reachability set behind on-demand DWARF type import.
//!
//! The eager import materializes every DIE of every unit. On a multi-GB debug file
//! most of those types are never named by a function the decompiler reads. This
//! module computes the DIEs a function or a global can reach: the defined
//! subprograms (`DW_AT_low_pc`, not declaration-only) and the CU-level variables
//! with a static address are the roots. The import pass also reads the
//! declaration-only subprograms (`dwarfdecls`), so `reachable_for_import` adds them
//! as roots. The edges are the references a type mapper follows (`DW_AT_type`,
//! `DW_AT_specification`/`DW_AT_abstract_origin`, `DW_AT_discr`) plus the DIE-tree
//! children. The walk is iterative, so a deep or cyclic type chain in a hostile file
//! cannot exhaust the stack. The option is off by default; the filter in the DWARF
//! pass only runs when it is on.

use std::collections::{BTreeMap, BTreeSet};

use super::DieSnap;

/// Is the option on? `LoadOptions::dwarfondemand` for the load in progress, else
/// off unless the load-time bridge says `on`.
pub fn enabled() -> bool {
    use unlace_decomp::loadoptions::{env, scoped};
    scoped(|o| o.dwarfondemand).unwrap_or_else(env::dwarfondemand)
}

/// The offsets of every DIE reachable from a defined subprogram or a static
/// global in one unit's snapshot. Offsets that name no DIE are ignored.
pub(super) fn reachable_from_definitions(dies: &BTreeMap<usize, DieSnap>) -> BTreeSet<usize> {
    walk(dies, is_root)
}

/// The offsets reachable from the roots of `reachable_from_definitions` plus the
/// declaration-only subprograms the declared-prototype pass reads.
pub(super) fn reachable_for_import(dies: &BTreeMap<usize, DieSnap>) -> BTreeSet<usize> {
    walk(dies, |die| is_root(die) || is_declared_subprogram(die))
}

/// Walk the edges from every DIE that `is_seed` accepts.
fn walk(dies: &BTreeMap<usize, DieSnap>, is_seed: impl Fn(&DieSnap) -> bool) -> BTreeSet<usize> {
    let mut seen = BTreeSet::new();
    let mut stack: Vec<usize> = dies
        .iter()
        .filter(|(_, d)| is_seed(*d))
        .map(|(&off, _)| off)
        .collect();
    while let Some(off) = stack.pop() {
        if !seen.insert(off) {
            continue;
        }
        let Some(die) = dies.get(&off) else { continue };
        stack.extend(die.type_ref);
        stack.extend(die.origin_ref);
        stack.extend(die.discr_ref);
        stack.extend(die.children.iter().copied());
    }
    seen
}

/// A root: a defined (not declaration-only) subprogram, or a CU-level variable
/// whose location is a static address.
fn is_root(die: &DieSnap) -> bool {
    match die.tag {
        gimli::DW_TAG_subprogram => die.low_pc.is_some() && !die.declaration,
        gimli::DW_TAG_variable => die.depth == 1 && die.addr_location.is_some(),
        _ => false,
    }
}

/// A declaration-only subprogram: an import whose prototype `dwarfdecls` reads.
fn is_declared_subprogram(die: &DieSnap) -> bool {
    matches!(die.tag, gimli::DW_TAG_subprogram) && die.declaration
}

#[cfg(test)]
mod tests;
