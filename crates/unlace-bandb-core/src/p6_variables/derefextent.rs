//! (unlace) `derefextent` -- a frame object a pointer reads or writes past its
//! first slot is one object.
//!
//! `MapState` lays one hint per frame slot the function touches directly, so
//! a 12-byte temporary that gcc -O0 fills through two stores (`mov %rcx,(%rax)`
//! and `mov %ecx,(%rdx)`) is an `unsigned long` and an `unsigned int`, and a
//! pointer to it that a `va_arg` of a 16-byte structure reads at offsets 0 and
//! 8 (`v3[1]`) reaches out of the first one into the second. The recompiled
//! function places two unrelated locals wherever its compiler likes, and the
//! second read sees whatever sits there.
//!
//! A frame address (a gathered, unindexed alias base) that is only dereferenced
//! names one object whose extent is what those dereferences reach: the address
//! may be copied, cast, joined with other pointers by a phi, and displaced by
//! constants, and every use of a value derived from it is a `LOAD` or a `STORE`
//! of it. An address that reaches a call, a comparison, arithmetic with a
//! variable or storage is not followed, and is left to the passes that read
//! those uses. When the reach covers two or more of the slot hints and no hint
//! that starts at the address is locked, shared, indexed or crossed by the
//! reach, the hints become one fixed array of the widest element every access
//! and slot agrees on, else of bytes. The reach stops at the next gathered
//! address in the frame and at the frame's end: a reach past either is left as
//! the slots were.

use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_base::address::sign_extend;
use unlace_base::space::AddrSpace;
use unlace_base::types::{int4, intb, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::VarnodeId;
use crate::dtype::{TypeFactory, type_metatype};
use crate::funcdata::Funcdata;
use crate::varmap::{MapState, RangeHint, RangeType};

/// The widest object this pass lays out.
const MAX_BYTES: intb = 4096;

/// Most values one walk follows.
const MAX_WALK: usize = 256;

/// The signed value of a constant Varnode.
fn constant(fd: &Funcdata, vn: Option<VarnodeId>) -> Option<intb> {
    let v = fd.vbank().get(vn?)?;
    if !v.is_constant() {
        return None;
    }
    let bits = v.get_size() as int4 * 8;
    Some(sign_extend(v.get_offset() as intb, bits - 1))
}

/// Every `(displacement, bytes)` a dereference of a value derived from `base`
/// reaches, or `None` when a value derived from it has any other use.
fn reach(fd: &Funcdata, base: VarnodeId) -> Option<Vec<(intb, int4)>> {
    let mut seen: BTreeMap<VarnodeId, intb> = BTreeMap::new();
    let mut pending = vec![(base, 0 as intb)];
    let mut out = Vec::new();
    while let Some((vn, disp)) = pending.pop() {
        match seen.get(&vn) {
            Some(&was) if was == disp => continue,
            Some(_) => return None,
            None => {
                seen.insert(vn, disp);
            }
        }
        if seen.len() > MAX_WALK {
            return None;
        }
        for id in fd.vbank().get(vn)?.descend_iter() {
            let op = fd.obank().get(id)?;
            if op.is_dead() {
                continue;
            }
            match op.code() {
                OpCode::CPUI_LOAD if op.get_in(1) == Some(vn) => {
                    let size = fd.vbank().get(op.get_out()?)?.get_size();
                    out.push((disp, size));
                }
                OpCode::CPUI_STORE if op.get_in(1) == Some(vn) && op.get_in(2) != Some(vn) => {
                    let size = fd.vbank().get(op.get_in(2)?)?.get_size();
                    out.push((disp, size));
                }
                OpCode::CPUI_COPY | OpCode::CPUI_CAST | OpCode::CPUI_MULTIEQUAL => {
                    pending.push((op.get_out()?, disp));
                }
                OpCode::CPUI_INT_ADD => {
                    let other = if op.get_in(0) == Some(vn) {
                        op.get_in(1)
                    } else {
                        op.get_in(0)
                    };
                    let by = constant(fd, other)?;
                    pending.push((op.get_out()?, disp.checked_add(by)?));
                }
                OpCode::CPUI_PTRSUB if op.get_in(0) == Some(vn) => {
                    let by = constant(fd, op.get_in(1))?;
                    pending.push((op.get_out()?, disp.checked_add(by)?));
                }
                OpCode::CPUI_PTRADD if op.get_in(0) == Some(vn) => {
                    let by = constant(fd, op.get_in(1))?
                        .checked_mul(constant(fd, op.get_in(2))?)?;
                    pending.push((op.get_out()?, disp.checked_add(by)?));
                }
                _ => return None,
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The end of the bytes a hint is known to cover.
fn last_byte(h: &RangeHint) -> intb {
    let elements = if h.range_type == RangeType::Open && h.highind >= 0 {
        h.highind as intb + 1
    } else {
        1
    };
    h.sstart + h.size as intb * elements
}

/// A hint that is one scalar or structure slot: not an array, open or indexed.
fn is_slot(h: &RangeHint) -> bool {
    h.range_type == RangeType::Fixed && h.type_.get_array_base().is_none()
}

/// Replace the slot hints one pointer reaches across with one fixed array.
#[doc(hidden)]
pub fn coalesce(fd: &Funcdata, state: &mut MapState, space: &Rc<AddrSpace>) {
    if space.get_word_size() != 1 {
        return;
    }
    let Some(types) = fd.get_arch().types_rc() else {
        return;
    };
    let frame_end = state.end_sstart().unwrap_or(0).min(0);
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let signed = |offset: uintb| sign_extend(space.wrap_offset(offset) as intb, bits);
    let refs: Vec<(intb, Option<VarnodeId>, VarnodeId)> = {
        let checker = state.checker_mut();
        checker
            .get_alias()
            .iter()
            .copied()
            .zip(checker.get_add_base())
            .map(|(offset, b)| (signed(offset), b.index, b.base))
            .collect()
    };
    // Every gathered address bounds the reach of the ones below it.
    let starts: Vec<intb> = refs.iter().map(|r| r.0).collect();
    // The reach of each distinct start: every base at it must agree.
    let mut reaches: BTreeMap<intb, Option<Vec<(intb, int4)>>> = BTreeMap::new();
    for (start, index, base) in &refs {
        if *start >= frame_end {
            continue;
        }
        let found = if index.is_some() { None } else { reach(fd, *base) };
        match (reaches.get_mut(start), found) {
            (None, found) => {
                reaches.insert(*start, found);
            }
            (Some(Some(all)), Some(more)) => all.extend(more),
            (Some(slot), _) => *slot = None,
        }
    }
    let mut taken_end = intb::MIN;
    for (start, accesses) in reaches {
        let Some(accesses) = accesses else { continue };
        if start < taken_end {
            continue;
        }
        let end = accesses
            .iter()
            .filter_map(|&(disp, size)| start.checked_add(disp)?.checked_add(size as intb))
            .max();
        let Some(end) = end else { continue };
        if accesses.iter().any(|&(disp, _)| disp < 0)
            || end > frame_end
            || end - start > MAX_BYTES
            || starts.iter().any(|&s| start < s && s < end)
        {
            continue;
        }
        let at = space.wrap_offset(start as uintb);
        if !state.covers(at, (end - start) as int4) {
            continue;
        }
        let hints = state.hints_mut();
        let overlaps = |h: &RangeHint| h.sstart < end && start < last_byte(h);
        let inside: Vec<&RangeHint> = hints.iter().filter(|h| overlaps(h)).collect();
        if inside.len() < 2
            || inside.iter().any(|h| {
                h.is_type_lock()
                    || h.flags & crate::varmap::SHARED_STORAGE != 0
                    || !is_slot(h)
                    || h.sstart < start
                    || last_byte(h) > end
            })
        {
            continue;
        }
        let width = [8, 4, 2, 1]
            .into_iter()
            .find(|&w: &intb| {
                (end - start) % w == 0
                    && start % w == 0
                    && accesses
                        .iter()
                        .all(|&(disp, size)| disp % w == 0 && size as intb % w == 0)
                    && inside
                        .iter()
                        .all(|h| (h.sstart - start) % w == 0 && h.size as intb % w == 0)
            })
            .unwrap_or(1);
        let Ok(element) = types.get_base(width as int4, type_metatype::TYPE_UNKNOWN) else {
            continue;
        };
        let Ok(array) = types.get_type_array(((end - start) / width) as int4, element) else {
            continue;
        };
        hints.retain(|h| !overlaps(h));
        state.add_range_pub(at, Some(array), 0, RangeType::Fixed, -1);
        taken_end = end;
    }
}
