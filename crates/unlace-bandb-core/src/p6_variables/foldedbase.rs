//! (unlace) An indexed stack base no object starts at.
//!
//! A compiler folds the constant term of an array index into the frame
//! displacement: `f[i - 4]` is read as `[rsp + i*4 - 0x10]`, and
//! `freq[c - 'a']` as `[rsp + c*4 - 0x184]`. The base address that results is not
//! where the array starts, and `MapState::gatherOpen` gave it an open range of its
//! own: the C declared a second array for it, and the accesses through it never
//! reached the elements the function initialised.
//!
//! [`relocate`] says where such a base points: below [`frame_floor`], where no
//! local can live, into the first frame reference above the floor; else, for an
//! index nothing bounds whose base would not join the reference above it, into
//! the lowest address the base's guards reach. `gather_open` puts the base's open
//! range there, and records the pair on the local scope, so that `AddTreeState`'s
//! nearest-array probe (`ScopeLocal::spacebase_nearest_arrayed_forward`) rebuilds
//! the address from the array however far it is: `v[i - 4]`, `v[c - 0x61]`.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

use unlace_base::address::{Address, sign_extend};
use unlace_base::space::AddrSpace;
use unlace_base::types::{int4, intb, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::varmap::{MapState, RangeType};

/// Bytes below the stack pointer a function that makes no call may use: the
/// largest red zone of the ABIs (System V x86-64 has 128 bytes, 64-bit PowerPC
/// 288).
const RED_ZONE: intb = 288;

/// The stack pointer's lowest offset and whether the function makes a call;
/// `Some(None)` when the function has no stack pointer input. Kept across
/// `Funcdata::clear`.
#[derive(Default)]
struct FloorSlot(Cell<Option<Option<(intb, bool)>>>);
crate::unlace_func_state!(FloorSlot, keep_across_clear: true);

/// Record [`stack_floor`] the first time `Funcdata::spacebase` marks the stack
/// pointer, while every op that moves it is still live: by the layout pass most
/// have been folded into the addresses and removed.
pub fn record_stack_floor(fd: &Funcdata, space: &Rc<AddrSpace>) {
    let slot = &fd.unlace_state::<FloorSlot>().0;
    if slot.get().is_none() {
        slot.set(Some(compute_floor(fd, space)));
    }
}

/// The lowest constant offset the stack pointer takes in the function, not
/// counting the return address a call pushes, and whether the function makes a
/// call, as [`record_stack_floor`] read them.
fn stack_floor(fd: &Funcdata) -> Option<(intb, bool)> {
    fd.unlace_state::<FloorSlot>().0.get().flatten()
}

/// The lowest frame offset a local of the function can start at: the stack
/// pointer's lowest offset, less the red zone when the function makes no call (a
/// call would overwrite the red zone).
pub fn frame_floor(fd: &Funcdata) -> Option<intb> {
    let (lowest, calls) = stack_floor(fd)?;
    Some(if calls {
        lowest
    } else {
        lowest.min(0) - RED_ZONE
    })
}

fn compute_floor(fd: &Funcdata, space: &Rc<AddrSpace>) -> Option<(intb, bool)> {
    if !space.stack_grows_negative() {
        return None;
    }
    let point = space.get_spacebase(0).ok()?;
    let addr = Address::new(Rc::clone(point.space.as_ref()?), point.offset);
    let input = fd.vbank().find_input(point.size as int4, &addr)?;
    let call_addrs: BTreeSet<Address> = (0..fd.num_calls())
        .filter_map(|i| fd.obank().get(fd.get_call_specs(i).get_op()))
        .map(|op| op.get_addr().clone())
        .collect();
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let mut lowest: Option<intb> = None;
    for vn in fd.vbank().iter_loc_size_addr(point.size as int4, &addr) {
        let Some(op) = fd
            .vbank()
            .get(vn)
            .and_then(|v| v.get_def())
            .and_then(|d| fd.obank().get(d))
        else {
            continue;
        };
        if call_addrs.contains(op.get_addr()) {
            continue; // the return address a call pushes
        }
        if let Some(off) = sp_offset(fd, input, vn, bits, 0) {
            lowest = Some(lowest.map_or(off, |l| l.min(off)));
        }
    }
    Some((lowest.unwrap_or(0), !call_addrs.is_empty()))
}

/// The constant offset of `vn` from the stack pointer's input, through copies and
/// constant additions and subtractions.
fn sp_offset(
    fd: &Funcdata,
    input: VarnodeId,
    vn: VarnodeId,
    bits: int4,
    depth: u32,
) -> Option<intb> {
    if vn == input {
        return Some(0);
    }
    if depth > 64 {
        return None;
    }
    let op = fd.obank().get(fd.vbank().get(vn)?.get_def()?)?;
    let constant = |slot: int4| {
        let c = fd.vbank().get(op.get_in(slot)?)?;
        c.is_constant()
            .then(|| sign_extend(c.get_offset() as intb, c.get_size() * 8 - 1))
    };
    let off = match op.code() {
        OpCode::CPUI_COPY => 0,
        OpCode::CPUI_INT_ADD => constant(1)?,
        OpCode::CPUI_INT_SUB => -constant(1)?,
        _ => return None,
    };
    let base = sp_offset(fd, input, op.get_in(0)?, bits, depth + 1)?;
    Some(sign_extend(base.wrapping_add(off), bits))
}

/// The frame floor and the lowest range `state` holds at or above it: where a
/// guard whose value-set range starts below the floor points.
pub fn floor_target(fd: &Funcdata, state: &mut MapState) -> Option<(intb, uintb)> {
    let floor = frame_floor(fd)?;
    let above = state
        .hints_mut()
        .iter()
        .filter(|h| h.range_type != RangeType::Endpoint && (floor..0).contains(&h.sstart))
        .min_by_key(|h| h.sstart)?;
    Some((floor, above.start))
}

/// Where an indexed base no object starts at points.
pub enum Relocation {
    /// Into the object at this frame address, above the base.
    To(uintb),
    /// Into the object of a lower indexed base, whose open range covers it.
    Inside,
}

/// An indexed frame base: the pointer `base` at frame `offset`, with `elem`-byte
/// elements, and whether the index's known bits bound it (`bounded_items`).
pub struct Site {
    pub base: VarnodeId,
    pub offset: uintb,
    pub elem: int4,
    pub bounded: bool,
}

/// Where the indexed base `site` points when no object starts at it, given
/// `starts` (the frame references the layout pass gathered, with the sizes of the
/// fixed ones; indexed bases left out) and `indexed` (every indexed base, with its
/// element size):
///
/// - below the frame floor, to the lowest start at or above the floor;
/// - else, when no start is at the base itself, the index's known bits do not
///   bound it (so `gatherOpen` assumes it reaches four elements), and the next
///   start above the base is not a fixed element-sized reference within those
///   four elements (one `attempt_join` would join to the base's range: `int
///   v[6]` read from `v[1]` up keeps `v[0]`):
///   - below the stack pointer (in the red zone a function without calls may
///     use), to the next start above the base when that is within the four
///     elements: the two arrays could not both hold them;
///   - when the base is only compared (nothing is loaded or stored through
///     it, and no call or store takes it), inside the four elements of a lower
///     indexed base, into that base's object (a loop's end address, `&f[n - 2]`
///     read as `rsp + n*4 + 4`, whose own element size may still be one byte);
///   - else to the lowest address the base's guards reach, when that is above
///     it and no start lies in between.
///
/// A target above the base is a whole number of elements above it. The frame
/// is below the incoming stack pointer, so a stack that grows up is left alone.
/// `None` leaves the base where it is.
pub fn relocate(
    fd: &Funcdata,
    space: &Rc<AddrSpace>,
    site: &Site,
    starts: &[(uintb, int4)],
    indexed: &[(uintb, int4)],
) -> Option<Relocation> {
    if site.elem <= 0 || !space.stack_grows_negative() {
        return None;
    }
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let signed = |o: uintb| sign_extend(space.wrap_offset(o) as intb, bits);
    let at = signed(site.offset);
    let lowest_above = |from: intb| {
        starts
            .iter()
            .map(|&(s, _)| s)
            .filter(|&s| (from..0).contains(&signed(s)))
            .min_by_key(|&s| signed(s))
    };
    let target = match frame_floor(fd) {
        Some(floor) if at < floor => lowest_above(floor)?,
        _ => {
            let next = lowest_above(at);
            let joins = next.is_some_and(|n| {
                signed(n) - at < 4 * site.elem as intb
                    && starts.iter().any(|&(s, size)| s == n && size == site.elem)
            });
            if site.bounded || joins || next.is_some_and(|n| signed(n) == at) {
                return None;
            }
            let below_sp = stack_floor(fd).is_some_and(|(sp, _)| at < sp);
            let red_zone = next.filter(|&n| below_sp && signed(n) - at < 4 * site.elem as intb);
            let uses = base_uses(fd, site.base);
            let compared_only = uses.as_ref().is_some_and(|u| u.accesses.is_empty());
            let lower = indexed
                .iter()
                .any(|&(other, size)| (1..4 * size as intb).contains(&(at - signed(other))));
            let guarded = uses
                .filter(|u| !u.compared)
                .and_then(|u| guarded_minimum(fd, space, u.accesses));
            match red_zone {
                Some(next) => next,
                None if compared_only && lower => return Some(Relocation::Inside),
                None => guarded.filter(|&m| next.is_none_or(|n| signed(n) >= signed(m)))?,
            }
        }
    };
    let gap = signed(target) - at;
    (gap > 0 && gap % site.elem as intb == 0).then_some(Relocation::To(target))
}

/// What is done with an indexed base, through copies and address arithmetic.
struct BaseUses {
    /// The LOADs and STOREs through it.
    accesses: Vec<(OpId, OpCode)>,
    /// Whether it is also compared.
    compared: bool,
}

/// The uses of `base`; `None` when it has a use that is neither an access nor a
/// comparison (a call argument, a stored value), which may reach memory through
/// it elsewhere.
fn base_uses(fd: &Funcdata, base: VarnodeId) -> Option<BaseUses> {
    let mut work = vec![base];
    let mut seen: Vec<VarnodeId> = Vec::new();
    let mut accesses = Vec::new();
    let mut compared = false;
    while let Some(vn) = work.pop() {
        if seen.contains(&vn) {
            continue;
        }
        if seen.len() >= 64 {
            return None;
        }
        seen.push(vn);
        for d in fd.vbank().get(vn)?.descend_iter() {
            let op = fd.obank().get(d)?;
            match op.code() {
                OpCode::CPUI_LOAD | OpCode::CPUI_STORE
                    if op.get_in(1) == Some(vn) && op.get_in(2) != Some(vn) =>
                {
                    accesses.push((d, op.code()));
                }
                OpCode::CPUI_COPY
                | OpCode::CPUI_CAST
                | OpCode::CPUI_PTRADD
                | OpCode::CPUI_PTRSUB
                    if op.get_in(0) == Some(vn) =>
                {
                    work.push(op.get_out()?);
                }
                OpCode::CPUI_INT_ADD => work.push(op.get_out()?),
                OpCode::CPUI_INT_EQUAL
                | OpCode::CPUI_INT_NOTEQUAL
                | OpCode::CPUI_INT_LESS
                | OpCode::CPUI_INT_LESSEQUAL
                | OpCode::CPUI_INT_SLESS
                | OpCode::CPUI_INT_SLESSEQUAL => compared = true,
                _ => return None,
            }
        }
    }
    Some(BaseUses { accesses, compared })
}

/// The lowest address `accesses` may reach, when each has a valid guard whose
/// range the value-set analysis refined.
fn guarded_minimum(
    fd: &Funcdata,
    space: &Rc<AddrSpace>,
    accesses: Vec<(OpId, OpCode)>,
) -> Option<uintb> {
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let guards = |code: OpCode| match code {
        OpCode::CPUI_LOAD => fd.get_load_guards(),
        _ => fd.get_store_guards(),
    };
    accesses
        .iter()
        .map(|&(op, code)| {
            guards(code)
                .iter()
                .find(|g| g.op == op && g.is_valid(fd, code) && g.get_step() != 0)
                .map(|g| g.get_minimum())
        })
        .collect::<Option<Vec<uintb>>>()?
        .into_iter()
        .min_by_key(|&m| sign_extend(space.wrap_offset(m) as intb, bits))
}

#[cfg(test)]
mod tests;
