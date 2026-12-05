//! (unlace) One frame array for call-escaped storage the function only reaches through the call.
//!
//! A frame address handed to a callee (`g(&buf)`) names an object whose length the
//! function never states: the hints of the slots around the first one say how
//! far the function itself touched, and the default layout makes one local of
//! each. When the function writes the slots after the escaped address and never
//! reads them back, or reads them only as values the callee defined, those
//! slots can reach the callee only through the escaped address, so they are the
//! escaped object's own bytes. Printing them as separate locals leaves the C
//! compiler free to place them anywhere, and the callee then reads the bytes
//! after the first local from whatever follows it.
//!
//! The pass finds each plain frame address that is a direct call argument and
//! lays one byte array over it. The array ends at the next address-taken base,
//! at the first slot the function reads back after writing it (a local of its
//! own), or at the end of the local frame, whichever comes first. It acts only
//! when at least one such slot sits after the first, and declines when a hint
//! over the region is locked, shared, a float, a pointer or a composite, or when
//! a slot the function treats as its own value lies inside it.
//!
//! The first layout waits until type propagation has settled, so a slot's type
//! is the one its accesses agree on; later passes keep the layout.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::address::sign_extend;
use unlace_base::space::AddrSpace;
use unlace_base::types::{int4, intb, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::VarnodeId;
use crate::dtype::{TypeFactory, type_metatype};
use crate::funcdata::Funcdata;
use crate::varmap::{MapState, RangeHint, RangeType, SHARED_STORAGE, TYPELOCK};

/// The widest array this pass lays out.
const MAX_BYTES: intb = 4096;

/// One accessed frame slot: its signed offset and width, whether the function
/// treats it as a value of its own (an operation writes it and another reads the
/// value back), and whether its type is plain integer storage.
struct Slot {
    off: intb,
    size: int4,
    own: bool,
    plain: bool,
    text: bool,
}

fn is_plumbing(code: OpCode) -> bool {
    matches!(code, OpCode::CPUI_INDIRECT | OpCode::CPUI_MULTIEQUAL)
}

fn plain_metatype(m: type_metatype) -> bool {
    matches!(
        m,
        type_metatype::TYPE_UNKNOWN
            | type_metatype::TYPE_INT
            | type_metatype::TYPE_UINT
            | type_metatype::TYPE_BOOL
    )
}

/// Does the frame address `base` reach a call as a direct argument, and nothing else
/// that moves it (an add, a store of the address, a comparison)?
fn reaches_call(fd: &Funcdata, base: VarnodeId) -> bool {
    let Some(v) = fd.vbank().get(base) else {
        return false;
    };
    let mut called = false;
    for d in v.descend_iter() {
        let Some(o) = fd.obank().get(d) else { continue };
        if o.is_dead() {
            continue;
        }
        if matches!(o.code(), OpCode::CPUI_CALL | OpCode::CPUI_CALLIND)
            && (1..o.num_input()).any(|s| o.get_in(s) == Some(base))
        {
            called = true;
        }
    }
    called
}

/// Every frame slot in `[lo, hi)` some real operation writes or reads, by offset.
fn slots(fd: &Funcdata, space: &Rc<AddrSpace>, lo: intb, hi: intb) -> Vec<Slot> {
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let from = Address::new(Rc::clone(space), space.wrap_offset(lo as uintb));
    let to = Address::new(Rc::clone(space), space.wrap_offset(hi as uintb));
    let mut by_slot: BTreeMap<(intb, int4), Slot> = BTreeMap::new();
    for vn in fd.vbank().iter_loc_addr_range(&from, &to) {
        let Some(v) = fd.vbank().get(vn) else {
            continue;
        };
        if v.is_free() || v.get_space().get_index() != space.get_index() {
            continue;
        }
        let off = sign_extend(v.get_offset() as intb, bits);
        if off < lo || off >= hi {
            continue;
        }
        let real_def = v
            .get_def()
            .and_then(|d| fd.obank().get(d))
            .is_some_and(|o| !is_plumbing(o.code()) || is_store_effect(fd, o, v));
        let read = super::storereach::is_read(fd, vn);
        if !real_def && !read {
            continue;
        }
        let plain = plain_metatype(v.get_type().get_metatype());
        let slot = by_slot.entry((off, v.get_size())).or_insert(Slot {
            off,
            size: v.get_size(),
            own: false,
            plain: true,
            text: false,
        });
        slot.own |= real_def && read;
        slot.plain &= plain;
        slot.text |= stores_text(fd, v);
    }
    by_slot.into_values().collect()
}

/// Is an `INDIRECT` a write the call stands for: it reads a value that does not
/// live at the output's own slot (a store the pass that moved it to the call
/// folded in), rather than the same slot's earlier value a call may change?
fn is_store_effect(fd: &Funcdata, op: &crate::op::PcodeOp, out: &crate::varnode::Varnode) -> bool {
    op.code() == OpCode::CPUI_INDIRECT
        && op
            .get_in(0)
            .and_then(|i| fd.vbank().get(i))
            .is_some_and(|input| {
                input.get_space().get_index() != out.get_space().get_index()
                    || input.get_offset() != out.get_offset()
                    || input.get_size() != out.get_size()
            })
}

/// Does the operation that defines `out` store the bytes of text, a string built in
/// place? The string rules fold such stores into one copy of the literal, and
/// they read the array as characters.
fn stores_text(fd: &Funcdata, out: &crate::varnode::Varnode) -> bool {
    let Some(op) = out.get_def().and_then(|d| fd.obank().get(d)) else {
        return false;
    };
    let value = match op.code() {
        OpCode::CPUI_COPY => op.get_in(0),
        OpCode::CPUI_INDIRECT if is_store_effect(fd, op, out) => op.get_in(0),
        _ => None,
    };
    let Some(c) = value
        .and_then(|i| fd.vbank().get(i))
        .filter(|c| c.is_constant())
    else {
        return false;
    };
    let bytes: Vec<u8> = (0..out.get_size().clamp(0, 8) as u32)
        .map(|i| ((c.get_offset() >> (8 * i)) & 0xff) as u8)
        .collect();
    crate::structsynth::bytes_text(&bytes) == Some(true)
}

/// Is a hint over the region something this pass may replace?
fn replaceable(h: &RangeHint, start: intb, end: intb) -> bool {
    if h.flags & (TYPELOCK | SHARED_STORAGE) != 0
        || h.sstart < start
        || (h.range_type == RangeType::Open && h.highind >= 0)
    {
        return false;
    }
    let elem = h
        .type_
        .get_array_base()
        .unwrap_or_else(|| Rc::clone(&h.type_));
    if !plain_metatype(elem.get_metatype()) || elem.is_enum_type() {
        return false;
    }
    let count = h.type_.num_elements().unwrap_or(1).max(1) as intb;
    h.sstart + h.size as intb * count <= end
}

/// The end of the array at `start`, or `None` when the evidence declines it.
fn measure(
    slots: &[Slot],
    start: intb,
    next_base: Option<intb>,
    frame_end: intb,
) -> Option<(intb, bool)> {
    let mut limit = next_base.map_or(frame_end, |b| b.min(frame_end));
    let mut later = false;
    for s in slots {
        let end = s.off + s.size as intb;
        if end <= start {
            continue;
        }
        if s.off < start || !s.plain {
            return None;
        }
        if s.off >= limit {
            break;
        }
        if s.own {
            if s.off == start {
                return None;
            }
            limit = s.off;
            break;
        }
        if end > limit {
            return None;
        }
        later |= s.off > start;
    }
    let text = slots
        .iter()
        .any(|s| s.text && s.off >= start && s.off + s.size as intb <= limit);
    (later && limit > start && limit - start <= MAX_BYTES).then_some((limit, text))
}

/// Replace the hints over each call-escaped frame object with one byte array.
#[doc(hidden)]
pub fn coalesce(fd: &Funcdata, state: &mut MapState, space: &Rc<AddrSpace>) {
    if !fd
        .get_arch()
        .unlace_options
        .get::<crate::escapedfill::EscapedFill>()
        .0
        || space.get_word_size() != 1
    {
        return;
    }
    let Some(types) = fd.get_arch().types_rc() else {
        return;
    };
    let frame_end = state.end_sstart().unwrap_or(0).min(0);
    let bits = space.get_addr_size() as int4 * 8 - 1;
    let signed = |offset: uintb| sign_extend(space.wrap_offset(offset) as intb, bits);
    let mut all: Vec<intb> = Vec::new();
    let mut escaped: Vec<intb> = Vec::new();
    {
        let checker = state.checker_mut();
        for (off, b) in checker
            .get_alias()
            .iter()
            .copied()
            .zip(checker.get_add_base())
        {
            let start = signed(off);
            all.push(start);
            if b.index.is_none() && start < frame_end && reaches_call(fd, b.base) {
                escaped.push(start);
            }
        }
    }
    escaped.sort_unstable();
    escaped.dedup();
    let Some(&lowest) = escaped.first() else {
        return;
    };
    let known = fd.filled_frame_arrays();
    let settled = fd.has_type_recovery_started()
        && !fd.is_type_recovery_exceeded()
        && fd.unlace_infertypes_settled();
    if known.is_empty() && !settled {
        return;
    }
    let (Ok(byte), Ok(unknown)) = (
        types.get_base(1, type_metatype::TYPE_INT),
        types.get_base(1, type_metatype::TYPE_UNKNOWN),
    ) else {
        return;
    };
    let seen = slots(fd, space, lowest, frame_end);
    let mut taken_end = intb::MIN;
    for start in escaped {
        if start < taken_end {
            continue;
        }
        let next_base = all.iter().copied().filter(|b| *b > start).min();
        let end = match known.iter().find(|(s, _, _)| *s == start) {
            Some((_, e, text)) => Some((*e, *text)),
            None if settled => {
                let at: uintb = space.wrap_offset(start as uintb);
                let mut reach = frame_end;
                while reach > start && !state.covers(at, (reach - start) as int4) {
                    reach -= 1;
                }
                measure(&seen, start, next_base, reach)
            }
            None => None,
        };
        let Some((end, text)) = end else { continue };
        let count = (end - start) as int4;
        let at: uintb = space.wrap_offset(start as uintb);
        if !state.covers(at, count) {
            continue;
        }
        let hints = state.hints_mut();
        let overlaps = |h: &RangeHint| h.sstart < end && h.sstart + (h.size as intb).max(1) > start;
        if hints
            .iter()
            .filter(|h| overlaps(h))
            .any(|h| !replaceable(h, start, end))
        {
            continue;
        }
        // Text reads as characters; every other storage is the unknown byte, whose
        // wider accesses print as one cast access and are not split per byte.
        let element = if text { &byte } else { &unknown };
        let Ok(array) = types.get_type_array(count, Rc::clone(element)) else {
            continue;
        };
        hints.retain(|h| !overlaps(h));
        state.add_range_pub(at, Some(array), 0, RangeType::Fixed, -1);
        fd.record_filled_frame_array(start, end, text);
        taken_end = end;
    }
}

crate::unlace_flag!(
    /// (unlace `escapedfill`) Lay one array over a call-escaped frame address. See
    /// [`crate::escapedfill`].
    EscapedFill,
    "escapedfill",
    "Call-escaped frame array",
    unset: false,
    shipped: false
);

/// The arrays a pass laid out: signed start and end. Kept across `Funcdata::clear` so later
/// passes keep the first measured layout.
#[derive(Default)]
struct FilledSlot(RefCell<Vec<(intb, intb, bool)>>);
crate::unlace_func_state!(FilledSlot, keep_across_clear: true);

/// The `escapedfill` pass's methods on [`Funcdata`], as an extension trait so the type can live
/// in a lower crate.
pub trait FuncdataEscapedfillExt {
    /// The frame arrays earlier passes laid out, as signed `(start, end, text)`.
    fn filled_frame_arrays(&self) -> Vec<(intb, intb, bool)>;
    /// Remember a frame array, replacing one at the same start.
    fn record_filled_frame_array(&self, start: intb, end: intb, text: bool);
}

impl FuncdataEscapedfillExt for crate::funcdata::Funcdata {
    fn filled_frame_arrays(&self) -> Vec<(intb, intb, bool)> {
        self.unlace_state::<FilledSlot>().0.borrow().clone()
    }
    fn record_filled_frame_array(&self, start: intb, end: intb, text: bool) {
        let mut all = self.unlace_state::<FilledSlot>().0.borrow_mut();
        all.retain(|(s, _, _)| *s != start);
        all.push((start, end, text));
    }
}
