//! The local a `<addr>@<storage>` target names, when the key is not exact.
//!
//! The key is the storage a variable lives in and the instruction that writes
//! it, as `split` takes it (`stablenames::high_holding`). A key `unlace idb`
//! made from Hex-Rays user data is looser in three ways:
//!
//! - Hex-Rays records a definition by its instruction or one byte into it
//!   (`xor r14d, r14d` at 0x401a44 defines a variable at 0x401a45), so a key
//!   that names no write is tried at the byte before. `unlace idb` already
//!   states the instruction; a key copied from Hex-Rays may not.
//! - A stack variable is not always written by the instruction Hex-Rays
//!   records for it (a vector copied out of the slot a call filled is defined
//!   at the copy), so a stack key whose instruction writes no instance of it is
//!   matched by its offset alone.
//! - Simplification may remove the write the key names (a register copy
//!   propagated into its uses); the variable that holds the value records the
//!   storage it was removed from, and the instruction that wrote it.
//! - A structure on the stack has no varnode of its full width at its start
//!   when only its members are accessed, so the key's start is matched against
//!   any variable whose storage contains it.
//!
//! Each step runs only when the ones before it found nothing, so an exact key
//! always means what it says.

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_decomp::context::HighVariableId;
use unlace_decomp::context::VarnodeId;
use unlace_decomp::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

/// The variable keyed by `storage` (`size` bytes) written at `at`.
pub(crate) fn locate(
    fd: &Funcdata,
    storage: &Address,
    size: int4,
    at: &Address,
) -> Option<HighVariableId> {
    let holding = |at: &Address| holding(fd, storage, size, at);
    if let Some(high) = holding(at) {
        return Some(high);
    }
    let before = at
        .get_space()
        .map(|space| Address::new(space.clone(), at.get_offset().wrapping_sub(1)));
    if let Some(high) = before.as_ref().and_then(|b| holding(b)) {
        return Some(high);
    }
    if let Some(high) = std::iter::once(at)
        .chain(before.as_ref())
        .find_map(|head| removed_write(fd, storage, head))
    {
        return Some(high);
    }
    let stack = fd.get_arch().manage().get_stack_space()?;
    if storage.get_space()?.get_index() != stack.get_index() {
        return None;
    }
    containing(fd, storage, size)
}

/// The variable with an instance keyed `(storage, at)` (`stablenames::key_matches`),
/// the one whose width is nearest `size` when pieces of the storage share its
/// address (R14 and R14B).
fn holding(fd: &Funcdata, storage: &Address, size: int4, at: &Address) -> Option<HighVariableId> {
    let key = (storage.clone(), at.clone());
    let mut best: Option<(i64, HighVariableId)> = None;
    for (high, h) in fd.high_bank().iter() {
        for i in 0..h.num_instances() {
            let id = h.get_instance(i);
            let Some(v) = fd.vbank().get(id) else {
                continue;
            };
            if v.is_free()
                || !unlace_decomp::stablenames::key_matches(
                    v.is_written(),
                    v.get_addr(),
                    &fd.vn_use_point(id),
                    &key,
                )
            {
                continue;
            }
            let distance = (i64::from(v.get_size()) - i64::from(size)).abs();
            if best.is_none_or(|(d, _)| distance < d) {
                best = Some((distance, high));
            }
        }
    }
    best.map(|(_, high)| high)
}

/// The variable that took over the value a write of `storage` at `head` held,
/// when simplification removed that write (a register copy propagated away),
/// from the storage it records as removed (`Funcdata::unlace_storage_sources`).
fn removed_write(fd: &Funcdata, storage: &Address, head: &Address) -> Option<HighVariableId> {
    fd.high_bank().iter().find_map(|(high, h)| {
        (0..h.num_instances())
            .any(|i| {
                fd.unlace_storage_sources(h.get_instance(i))
                    .iter()
                    .any(|source| {
                        &source.address == storage && source.write_address.as_ref() == Some(head)
                    })
            })
            .then_some(high)
    })
}

/// The variable with an instance whose storage holds the first byte of
/// `storage`: one starting there if any, else the narrowest one around it.
fn containing(fd: &Funcdata, storage: &Address, size: int4) -> Option<HighVariableId> {
    let key = storage.get_offset();
    let space = storage.get_space()?.get_index();
    let mut best: Option<(bool, i64, HighVariableId)> = None;
    for (high, h) in fd.high_bank().iter() {
        for i in 0..h.num_instances() {
            let Some(v) = fd.vbank().get(h.get_instance(i)) else {
                continue;
            };
            if v.is_free() || v.get_space().get_index() != space {
                continue;
            }
            let into = key.wrapping_sub(v.get_offset());
            if into >= v.get_size() as u64 {
                continue;
            }
            let rank = (
                into != 0,
                (i64::from(v.get_size()) - i64::from(size)).abs(),
                high,
            );
            if best.is_none_or(|b| (rank.0, rank.1) < (b.0, b.1)) {
                best = Some(rank);
            }
        }
    }
    best.map(|(_, _, high)| high)
}

/// The name `high` prints under, when it prints as a variable.
pub(crate) fn printed(fd: &Funcdata, high: HighVariableId) -> Option<String> {
    unlace_decomp::libcnames::shown_number(fd, high)
        .or_else(|| fd.high_bank().get(high).and_then(|h| h.unlace_name()))
        .map(str::to_string)
}

/// The local Symbol whose storage holds the first byte of the stack `storage`: an
/// object the function only takes the address of (a structure a call fills) has a
/// Symbol over its slot and no varnode in it.
pub(crate) fn symbol_at(fd: &Funcdata, storage: &Address) -> Option<String> {
    let lm = fd.get_scope_local()?;
    let info = lm.query_container_for_link(storage, &Address::new_invalid())?;
    (!info.display_name.is_empty()).then_some(info.display_name)
}

/// The printed variable the value keyed `(storage, at)` ends up in, when the key
/// names a write simplification moved into another variable or left unnamed: from
/// the instances of `found` (a variable keyed but not printed), else from the
/// outputs of the operations at `at` (those writing `storage` when any do), forward
/// through the operations that pass a value on unchanged. One variable binds; none,
/// or several, is the reason the key binds nothing.
pub(crate) fn carrier(
    fd: &Funcdata,
    found: Option<HighVariableId>,
    storage: &Address,
    at: &Address,
) -> Result<HighVariableId, String> {
    let mut start: Vec<VarnodeId> = match found {
        Some(high) => fd
            .high_bank()
            .get(high)
            .map(|h| (0..h.num_instances()).map(|i| h.get_instance(i)).collect())
            .unwrap_or_default(),
        None => {
            let outputs: Vec<VarnodeId> = fd
                .obank()
                .iter_at(at)
                .filter_map(|(_, op)| fd.obank().get(op))
                .filter(|op| !op.is_dead())
                .filter_map(|op| op.get_out())
                .collect();
            let writing: Vec<VarnodeId> = outputs
                .iter()
                .copied()
                .filter(|&vn| fd.vbank().get(vn).is_some_and(|v| v.get_addr() == storage))
                .collect();
            if writing.is_empty() { outputs } else { writing }
        }
    };
    if start.is_empty() {
        return Err(format!(
            "no local has an instance in that storage written at {:#x}, and nothing the \
             instruction writes survives simplification",
            at.get_offset()
        ));
    }
    let mut seen: std::collections::BTreeSet<VarnodeId> = Default::default();
    let mut holders: Vec<HighVariableId> = Vec::new();
    while let Some(vn) = start.pop() {
        if !seen.insert(vn) || seen.len() > 256 {
            continue;
        }
        let Some(v) = fd.vbank().get(vn) else {
            continue;
        };
        if let Some(high) = v.get_high()
            && Some(high) != found
            && printed(fd, high).is_some()
        {
            if !holders.contains(&high) {
                holders.push(high);
            }
            continue;
        }
        for op in v.descend_iter() {
            let Some(op) = fd.obank().get(op) else {
                continue;
            };
            if matches!(
                op.code(),
                OpCode::CPUI_COPY
                    | OpCode::CPUI_CAST
                    | OpCode::CPUI_MULTIEQUAL
                    | OpCode::CPUI_INDIRECT
            ) && let Some(out) = op.get_out()
            {
                start.push(out);
            }
        }
    }
    let at = at.get_offset();
    match holders.as_slice() {
        [high] => Ok(*high),
        [] => Err(format!(
            "the value written at {at:#x} is used in place: no variable holds it"
        )),
        many => Err(format!(
            "the value written at {at:#x} reaches {} variables ({}); key one of them",
            many.len(),
            many.iter()
                .filter_map(|h| printed(fd, *h))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}
