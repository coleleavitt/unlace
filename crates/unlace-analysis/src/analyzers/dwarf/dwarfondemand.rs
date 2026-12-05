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
//! cannot exhaust the stack. Each reachable DIE also keeps its ancestors (the namespace,
//! class and impl DIEs that qualify its name), but not their other children: a filtered
//! import must name a function `ns::Class::method` as the eager one does. The option is off by default; the filter in the DWARF
//! pass only runs when it is on.

use std::collections::{BTreeMap, BTreeSet};

use super::{DieSnap, Reader, die_ref};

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
    let mut kept = seen.clone();
    for off in &seen {
        let mut parent = dies.get(off).and_then(|d| d.parent);
        while let Some(p) = parent {
            if !kept.insert(p) {
                break;
            }
            parent = dies.get(&p).and_then(|d| d.parent);
        }
    }
    kept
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

// The DIEs a light pass over one unit can reach: a superset of the exact set in
// reachable_for_import, read from tags and edge attributes alone, so the snapshot
// can skip every other DIE. The roots are the unit's own DIE, the subprograms that
// are defined or declared, and the CU-level variables with a location.
pub(super) fn reachable_offsets(unit: &gimli::Unit<Reader<'_>>) -> BTreeSet<usize> {
    let mut roots = Vec::new();
    let mut edges: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut parents: Vec<(usize, isize)> = Vec::new();
    let mut parent_of: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cursor = unit.entries();
    while let Ok(Some(entry)) = cursor.next_dfs() {
        let off = entry.offset().0;
        let depth = entry.depth();
        while let Some(&(_, d)) = parents.last() {
            if d >= depth {
                parents.pop();
            } else {
                break;
            }
        }
        if let Some(&(parent, _)) = parents.last() {
            edges.entry(parent).or_default().push(off);
            parent_of.insert(off, parent);
        }
        let tag = entry.tag();
        let declaration = matches!(
            entry.attr_value(gimli::DW_AT_declaration),
            Some(gimli::AttributeValue::Flag(true))
        );
        let has_low_pc = entry.attr_value(gimli::DW_AT_low_pc).is_some();
        let has_location = entry.attr_value(gimli::DW_AT_location).is_some();
        let root = depth == 0
            || (tag == gimli::DW_TAG_subprogram && (declaration || has_low_pc))
            || (tag == gimli::DW_TAG_variable && depth == 1 && has_location);
        if root {
            roots.push(off);
        }
        for attr in [
            gimli::DW_AT_type,
            gimli::DW_AT_specification,
            gimli::DW_AT_abstract_origin,
            gimli::DW_AT_discr,
        ] {
            if let Some(target) = entry.attr_value(attr).and_then(|v| die_ref(unit, v)) {
                edges.entry(off).or_default().push(target);
            }
        }
        if entry.has_children() {
            parents.push((off, depth));
        }
    }
    let mut seen = BTreeSet::new();
    let mut stack = roots;
    while let Some(off) = stack.pop() {
        if !seen.insert(off) {
            continue;
        }
        if let Some(next) = edges.get(&off) {
            stack.extend(next.iter().copied());
        }
    }
    let mut kept = seen.clone();
    for off in &seen {
        let mut parent = parent_of.get(off).copied();
        while let Some(p) = parent {
            if !kept.insert(p) {
                break;
            }
            parent = parent_of.get(&p).copied();
        }
    }
    kept
}

#[cfg(test)]
mod tests;
