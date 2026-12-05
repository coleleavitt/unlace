//! Overlapping scalar pieces of one storage owner (unlace `pieceviews`).
//!
//! A function that stores a wide global as a whole and reads or writes a part of it (clang's
//! `movabs` of eight bytes beside a four-byte read of the upper half) names two globals,
//! `dat_4040` and `dat_4044`, whose bytes overlap. Two `extern` declarations would make one
//! storage two objects, so the exporter declared neither and the function did not compile.
//! The owner is the lowest start of a connected group of overlaps; when it holds every byte
//! of the group, it is declared as it is used and each other piece is a macro over its
//! address, `#define dat_4044 (*(unsigned int *)((unsigned char *)&dat_4040 + 0x4))`, so a
//! store through either reaches the same bytes. A character array that is the owner (a
//! literal the neighbouring words are read past) grows to cover the group; a group of
//! character arrays only keeps [`crate::stringoverlaps`], which spells the views as arrays.
use std::collections::{BTreeMap, BTreeSet};

use unlace_decomp::decompile_drive::GlobalInfo;

/// The declaration (the owner's `extern`) or macro (a piece) printed at each start of the
/// groups this can declare. `taken` are the starts another rule has already decided.
pub(crate) fn declarations<'a>(
    globals: impl Iterator<Item = &'a GlobalInfo>,
    occupied: &BTreeSet<String>,
    header: &[&str],
    taken: &BTreeMap<u64, String>,
) -> BTreeMap<u64, String> {
    let reserved: BTreeSet<&str> = header
        .iter()
        .flat_map(|text| words(text))
        .collect();
    let mut by_address: BTreeMap<u64, Vec<&GlobalInfo>> = BTreeMap::new();
    let mut names: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    for global in globals {
        by_address.entry(global.address).or_default().push(global);
        names
            .entry(&global.name)
            .or_default()
            .insert(global.address);
    }
    let mut result = BTreeMap::new();
    let mut group: Vec<(u64, &[&GlobalInfo])> = Vec::new();
    let mut reach = 0;
    for (&address, entries) in &by_address {
        if !group.is_empty() && address >= reach {
            declare_group(&group, &names, occupied, &reserved, taken, &mut result);
            group.clear();
            reach = 0;
        }
        let size = entries
            .iter()
            .map(|g| g.size.max(1) as u64)
            .max()
            .unwrap_or(1);
        reach = reach.max(address.saturating_add(size));
        group.push((address, entries.as_slice()));
    }
    declare_group(&group, &names, occupied, &reserved, taken, &mut result);
    result
}

/// One start of a group: the name, the size, and the type text of its one declaration.
struct Piece<'a> {
    address: u64,
    name: &'a str,
    size: u64,
    declaration: &'a str,
    ty: &'a str,
    /// A `char` array: its length is the size, and a view of it is an array pointer.
    string: bool,
}

fn declare_group(
    group: &[(u64, &[&GlobalInfo])],
    names: &BTreeMap<&str, BTreeSet<u64>>,
    occupied: &BTreeSet<String>,
    reserved: &BTreeSet<&str>,
    taken: &BTreeMap<u64, String>,
    result: &mut BTreeMap<u64, String>,
) {
    if group.len() < 2 || group.iter().any(|(address, _)| taken.contains_key(address)) {
        return;
    }
    let Some(pieces) = group
        .iter()
        .map(|(address, entries)| piece(*address, entries, names))
        .collect::<Option<Vec<_>>>()
    else {
        return;
    };
    let owner = &pieces[0];
    if pieces
        .iter()
        .any(|p| occupied.contains(p.name) || reserved.contains(p.name))
    {
        return;
    }
    let Some(end) = owner.address.checked_add(owner.size) else {
        return;
    };
    let Some(reach) = pieces
        .iter()
        .map(|p| p.address.checked_add(p.size))
        .collect::<Option<Vec<_>>>()
        .and_then(|ends| ends.into_iter().max())
    else {
        return;
    };
    // A string literal is the front of the object its neighbours read past: the owner
    // that is one grows to cover them, as the bytes are there.
    let owner_declaration = if reach <= end {
        owner.declaration.to_string()
    } else if owner.string {
        format!("char {}[{}]", owner.name, reach - owner.address)
    } else {
        return;
    };
    result.insert(owner.address, format!("extern {owner_declaration};"));
    for p in &pieces[1..] {
        let offset = p.address - owner.address;
        let view = if p.string {
            format!(
                "#define {} (*(char (*)[{}])((unsigned char *)&{} + 0x{:x}))",
                p.name, p.size, owner.name, offset,
            )
        } else {
            format!(
                "#define {} (*({} *)((unsigned char *)&{} + 0x{:x}))",
                p.name, p.ty, owner.name, offset,
            )
        };
        result.insert(p.address, view);
    }
}

fn piece<'a>(
    address: u64,
    entries: &[&'a GlobalInfo],
    names: &BTreeMap<&str, BTreeSet<u64>>,
) -> Option<Piece<'a>> {
    let first = *entries.first()?;
    let size = u64::try_from(first.size).ok()?;
    let string = first.declaration == format!("char {}[{}]", first.name, first.size);
    let ty = if string {
        "char"
    } else {
        first
            .declaration
            .strip_suffix(first.name.as_str())?
            .trim_end()
    };
    if !crate::projectfunctionnames::identifier(&first.name)
        || names.get(first.name.as_str())?.len() != 1
        || !(string && size > 0 || matches!(size, 1 | 2 | 4 | 8 | 16))
        || ty.is_empty()
        || ty.contains(['[', '(', '{'])
        || entries.iter().any(|g| {
            g.name != first.name
                || g.declaration != first.declaration
                || g.size != first.size
                || g.elem
        })
    {
        return None;
    }
    Some(Piece {
        address,
        name: &first.name,
        size,
        declaration: &first.declaration,
        ty,
        string,
    })
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

#[cfg(test)]
#[path = "pieceviews/tests.rs"]
mod tests;
