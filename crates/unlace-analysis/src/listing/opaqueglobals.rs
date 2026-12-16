//! (unlace `opaquepredicate globals`) Which writable data the program may
//! write: the whole-program scan behind `unlace_decomp::opaqueglobals`.
//!
//! It is the walk `unlace_floatglobals` takes (every function from its entry,
//! registers and stack slots followed as constants), filing three more
//! things:
//!
//! - every store whose address is known, with its width;
//! - every address in writable data the code holds as a value rather than
//!   dereferences on the spot: moved into a register or a stack slot, stored
//!   to memory, or used in arithmetic whose result the walk does not know
//!   (`arr[i]` adds an index to `arr`);
//! - every pointer-sized word of loaded data, at any byte offset, that holds
//!   such an address
//!   (`int *p = &g;`), unless it is the address of a slot the run-time loader
//!   fills, which the relocation table itself spells.
//!
//! A held address may be stored through later, at an offset the scan cannot
//! see. It dirties the named object it lies in. Outside every named object
//! it dirties the [`ESCAPE_REACH`] bytes after it that no named object
//! claims, the reach `unlace_floatglobals` gives an escaped address. A named
//! object wider than a scalar that ends at the address, or starts within a
//! pointer width after it, is dirty as well: an end pointer walks down into
//! the first, and a biased base (`arr - 1`) indexes up into the second. The
//! run-time loader's slots (`LoadImage::unlace_runtime_written`) are dirty too.
//!
//! Read-only data counts as data nothing writes: its sections are listed
//! with the writable ones.
//!
//! Nothing is clean when a function was too long to walk to its end, when
//! the image cannot list its loader slots, or when initialized data could not
//! be read (its pointers and values are unknown, not zero).

use std::collections::BTreeSet;

use unlace_decomp::architecture::Architecture;
use unlace_decomp::dtype::type_metatype;
use unlace_decomp::floatglobals::FloatScan;
use unlace_decomp::opaqueglobals::UnwrittenGlobals;
use unlace_sleigh::loadimage::section_flags;

use super::floatglobals::{Evidence, Image, walk};

/// How far past a held address outside every named object a store through
/// it may reach.
const ESCAPE_REACH: u64 = 256;
/// The widest object taken for a scalar: a pointer to its neighbour is not a
/// pointer one element off its end.
const SCALAR: u64 = 8;

/// The stores and held addresses the walk has filed.
#[derive(Default)]
pub(super) struct Writes {
    stores: BTreeSet<(u64, u64)>,
    taken: BTreeSet<u64>,
    /// A function's walk stopped at its instruction limit.
    pub(super) incomplete: bool,
}

impl Writes {
    pub(super) fn store(&mut self, at: u64, size: u32) {
        self.stores.insert((at, at.saturating_add(u64::from(size))));
    }

    pub(super) fn take(&mut self, at: u64) {
        self.taken.insert(at);
    }
}

/// The writable data of the loaded program and the part of it that may be
/// written. Empty, so that nothing reads as constant, when the scan cannot
/// vouch for the whole program.
pub fn scan(arch: &Architecture, input: &FloatScan) -> UnwrittenGlobals {
    let loader = arch.translate().loader_rc();
    let Some(external) = loader
        .try_borrow()
        .ok()
        .and_then(|l| l.unlace_runtime_written())
    else {
        return UnwrittenGlobals::default();
    };
    let objects = named_objects(arch);
    walk(arch, input, |image, evidence, ptr| {
        decide(image, evidence, ptr, &objects, external)
    })
    .flatten()
    .unwrap_or_default()
}

/// `[lo, hi)` of every sized data symbol in the default data space, sorted.
fn named_objects(arch: &Architecture) -> Vec<(u64, u64)> {
    let (Some(scope), Some(space)) = (
        arch.symboltab.get_global_scope(),
        arch.manage().get_default_data_space(),
    ) else {
        return Vec::new();
    };
    let mut objects: Vec<(u64, u64)> = arch
        .symboltab
        .scope_space_symbol_specs(scope, space.get_index() as usize)
        .into_iter()
        .filter(|(_, ct, _, _)| ct.get_metatype() != type_metatype::TYPE_CODE && ct.get_size() > 0)
        .map(|(_, ct, addr, _)| {
            (
                addr.get_offset(),
                addr.get_offset().saturating_add(ct.get_size() as u64),
            )
        })
        .collect();
    objects.sort_unstable();
    objects
}

fn decide(
    image: &Image,
    evidence: &Evidence,
    ptr: u32,
    objects: &[(u64, u64)],
    mut external: Vec<(u64, u64)>,
) -> Option<UnwrittenGlobals> {
    let writes = &evidence.writes;
    if writes.incomplete || !matches!(ptr, 4 | 8) {
        return None;
    }
    let data: Vec<&super::floatglobals::Section> = image
        .sections
        .iter()
        .filter(|s| s.flags & section_flags::CODE == 0)
        .collect();
    // Initialized data the scan could not read may hold pointers it cannot
    // see, and its own values are unknown, not zero.
    if data
        .iter()
        .any(|s| s.bytes.is_none() && s.flags & section_flags::NOLOAD == 0)
    {
        return None;
    }
    let mut taken: BTreeSet<u64> = writes.taken.union(&evidence.escapes).copied().collect();
    external.sort_unstable();
    for bytes in data.iter().filter_map(|s| s.bytes.as_deref()) {
        for value in words(bytes, ptr as usize, image.big_endian) {
            let slot = external.partition_point(|&(lo, _)| lo <= value);
            let filled = slot > 0 && value < external[slot - 1].1;
            if image.is_writable_data(value) && !filled {
                taken.insert(value);
            }
        }
    }
    let mut dirty = external;
    dirty.extend(writes.stores.iter().copied());
    dirty.extend(held_reach(objects, &taken, u64::from(ptr)));
    let data = data
        .iter()
        .map(|s| (s.lo, s.hi, s.bytes.is_some()))
        .collect();
    Some(UnwrittenGlobals::new(data, dirty))
}

/// Every `width`-byte word of `bytes`, at every byte offset: a packed field
/// holds a pointer at any alignment.
fn words(bytes: &[u8], width: usize, big_endian: bool) -> impl Iterator<Item = u64> + '_ {
    bytes.windows(width).map(move |word| {
        let mut raw = [0u8; 8];
        if big_endian {
            raw[8 - width..].copy_from_slice(word);
            u64::from_be_bytes(raw)
        } else {
            raw[..width].copy_from_slice(word);
            u64::from_le_bytes(raw)
        }
    })
}

/// The ranges a store through each held address may reach (see the module
/// docs), over the sorted named `objects`.
fn held_reach(objects: &[(u64, u64)], taken: &BTreeSet<u64>, reach: u64) -> Vec<(u64, u64)> {
    // The furthest end among the objects up to each index: walking back from
    // an address stops once no earlier object can still reach it.
    let furthest: Vec<u64> = objects
        .iter()
        .scan(0u64, |m, o| {
            *m = (*m).max(o.1);
            Some(*m)
        })
        .collect();
    let reaching = |after: usize, end: u64| {
        objects[..after]
            .iter()
            .zip(&furthest[..after])
            .rev()
            .take_while(move |&(_, &m)| m >= end)
            .map(|(o, _)| *o)
    };
    let mut dirty = Vec::new();
    for &at in taken {
        let after = objects.partition_point(|&(start, _)| start <= at);
        let around: Vec<(u64, u64)> = reaching(after, at.saturating_add(1))
            .filter(|o| o.1 > at)
            .collect();
        if around.is_empty() {
            let floor = after.checked_sub(1).map_or(0, |i| furthest[i]);
            let ceiling = objects.get(after).map_or(u64::MAX, |o| o.0);
            dirty.push((
                at.saturating_sub(reach).max(floor.min(at)),
                at.saturating_add(ESCAPE_REACH).min(ceiling),
            ));
        }
        dirty.extend(around);
        let before = reaching(after, at).filter(|o| o.1 == at);
        let ahead = objects[after..]
            .iter()
            .take_while(|o| o.0 <= at.saturating_add(reach))
            .copied();
        dirty.extend(before.chain(ahead).filter(|o| o.1 - o.0 > SCALAR));
    }
    dirty
}

#[cfg(test)]
mod tests;
