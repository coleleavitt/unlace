//! (unlace) A constant a function returns that is the address of its program data
//! is a pointer (P5).
//!
//! `ActionConstantPtr::isPointer` lets a constant a RETURN hands back be a
//! pointer (`return out;` for a `static char out[N]`), but only once a global
//! Symbol covers the address; a stripped image has none for most of its data, so
//! the constant keeps the integer type the RETURN votes. The function is then
//! declared `unsigned long`, returns `0x4011`, and the `globalref` printer, which
//! names only pointer-typed constants, cannot print `&dat_4011`.
//!
//! [`returned_address_vote`] offers a pointer for a pointer-width constant read
//! only by RETURNs, where the fold says no more than an integer or unknown, the
//! value lies in a section the loader classifies as program data, it passes
//! `isPointer`'s mask filter (`bit_transitions >= 3`), and neither the constant
//! nor the prototype's output is locked. The pointee is the one this function
//! already reads the address at: another constant of the same value typed a
//! pointer to something (a subscript, a callee's `char *`), else the type of a
//! direct access starting there; otherwise `void`.
//!
//! [`added_base_type`] is `isPointer`'s INT_ADD arm without the Symbol: the
//! constant term of a sum the function uses as a pointer is that pointer's
//! base. `ActionConstantPtr` types the constant with it, and the `globalref`
//! printer asks it of a sum rebuilt after the last type pass.

use std::rc::Rc;

use unlace_base::address::{Address, bit_transitions};
use unlace_base::space::AddrSpace;
use unlace_num::opcodes::OpCode;

use crate::context::VarnodeId;
use crate::dtype::{Datatype, type_metatype};
use crate::elemptr::{ElemPtr, FuncdataElemptrExt, Obj};
use crate::funcdata::Funcdata;

/// The pointer type for the returned data-address constant `vn`, whose folded
/// type is `ct`, or `None` when the rule does not speak.
pub fn returned_address_vote(
    data: &Funcdata,
    vn: VarnodeId,
    ct: &Rc<Datatype>,
) -> Option<Rc<Datatype>> {
    if !matches!(
        ct.get_metatype(),
        type_metatype::TYPE_INT | type_metatype::TYPE_UINT | type_metatype::TYPE_UNKNOWN
    ) {
        return None;
    }
    let v = data.vbank().get(vn)?;
    if !v.is_constant() || v.is_type_lock() || v.has_no_descend() {
        return None;
    }
    let arch = Rc::clone(data.get_arch());
    if !arch.infer_pointers() || data.get_func_proto().is_output_locked() {
        return None;
    }
    let spc = Rc::clone(arch.manage().get_default_data_space()?);
    let size = v.get_size();
    let off = v.get_offset();
    if size != spc.get_addr_size() as i32
        || !crate::rangeutil::in_ranges(&arch.elem_ptr_ranges, off)
        || bit_transitions(off, size) < 3
    {
        return None;
    }
    if !only_returned(data, vn) {
        return None;
    }
    let tlst = arch.types()?;
    let pointee = known_pointee(data, vn, &spc, off, size)
        .map(Ok)
        .unwrap_or_else(|| tlst.get_type_void())
        .ok()?;
    tlst.get_type_pointer(size, pointee, spc.get_word_size())
        .ok()
}

/// `isPointer`'s INT_ADD arm without the Symbol, for `ActionConstantPtr`: the
/// constant `vn` that `op` adds to an operand that is not a pointer, where the
/// sum is a pointer to a sized type, is the base of that pointer when its value
/// is in program data and no global Symbol covers it (else `isPointer` links it).
///
/// That base names a table, which a project's header declares once, so its
/// element must agree across functions, and only `elemptr`'s batch checks that.
/// The arm therefore answers only where `elemptr` may type tables (the option on
/// and a batch to agree in), and not for a table `elemptr` typed in this pass or
/// one its batch blocked here because another function reads it at another
/// element.
///
/// `op` may also be a same-width integer CAST whose output is the term: the
/// printer meets the constant there once `ActionSetCasts` has run. The type
/// pass asks only of a constant a sum reads directly.
pub fn added_base_type(
    data: &Funcdata,
    vn: VarnodeId,
    op: crate::context::OpId,
) -> Option<Rc<Datatype>> {
    added_base(data, vn, op, false)
}

/// [`added_base_type`], also answering for a sum the function uses as a `void
/// *` (`memchr((void *)(v3 + 0x22ad), ...)`): the constant is the base of
/// that pointer too, though it says nothing of the element. For the printer,
/// which names the base behind its integer type; never a type to give it.
pub fn added_base_pointer(
    data: &Funcdata,
    vn: VarnodeId,
    op: crate::context::OpId,
) -> Option<Rc<Datatype>> {
    added_base(data, vn, op, true)
}

fn added_base(
    data: &Funcdata,
    vn: VarnodeId,
    op: crate::context::OpId,
    void: bool,
) -> Option<Rc<Datatype>> {
    let o = data.obank().get(op)?;
    let v = data.vbank().get(vn)?;
    // The printer may meet the constant under the integer CAST `ActionSetCasts`
    // put between it and the sum (`v3 + (long)0x4010`); the sum is the cast's.
    let (start, first) = match o.code() {
        OpCode::CPUI_INT_ADD => (vn, op),
        OpCode::CPUI_CAST => {
            let out_id = o.get_out()?;
            let out = data.vbank().get(out_id)?;
            if out.get_size() != v.get_size()
                || out.get_type().get_metatype() == type_metatype::TYPE_PTR
            {
                return None;
            }
            (out_id, data.lone_descend(out_id)?)
        }
        _ => return None,
    };
    let arch = data.get_arch();
    let spc = arch.manage().get_default_data_space()?;
    let off = v.get_offset();
    if !v.is_constant()
        || v.is_type_lock()
        || v.get_size() != spc.get_addr_size() as i32
        || !crate::rangeutil::in_ranges(&arch.elem_ptr_ranges, off)
        || bit_transitions(off, v.get_size()) < 3
    {
        return None;
    }
    if !arch.unlace_options.get::<ElemPtr>().0
        || !data.unlace_elemptr_objects()
        || data.unlace_elemptr_typed_constant(off)
        || data.unlace_elemptr_blocked(Obj::Table(off))
    {
        return None;
    }
    // Up the additive chain the constant is a term of, to the first sum typed a
    // pointer; no other term on the way may be a pointer itself.
    let (mut cur, mut add) = (start, first);
    let mut depth = 0;
    let ptr = loop {
        depth += 1;
        if depth > 4 {
            return None;
        }
        let a = data.obank().get(add)?;
        if a.code() != OpCode::CPUI_INT_ADD || a.num_input() != 2 {
            return None;
        }
        let other = a.get_in(1 - a.get_slot(cur))?;
        if data.vbank().get(other)?.get_type().get_metatype() == type_metatype::TYPE_PTR {
            return None;
        }
        let out_id = a.get_out()?;
        let out = data.vbank().get(out_id)?;
        if out.get_size() != v.get_size() {
            return None;
        }
        if out.get_type().get_metatype() == type_metatype::TYPE_PTR {
            break Rc::clone(out.get_type());
        }
        if let Some(ptr) = accessed_through(data, out_id) {
            break ptr;
        }
        cur = out_id;
        add = data.lone_descend(out_id)?;
    };
    if ptr.get_word_size().unwrap_or(1) != 1 {
        return None;
    }
    let to = ptr.get_ptr_to()?;
    match to.get_metatype() {
        type_metatype::TYPE_CODE | type_metatype::TYPE_SPACEBASE => return None,
        type_metatype::TYPE_VOID if !void => return None,
        _ => {}
    }
    let addr = Address::new(Rc::clone(spc), off);
    if arch
        .query_container_global(&addr, 1, &Address::new_invalid())
        .is_some()
    {
        return None;
    }
    Some(ptr)
}

/// The pointer type the only reader of the address `addr` gives it: a pointer
/// to the value a LOAD or STORE moves through it (`TypeOpLoad`/`TypeOpStore`),
/// or the type of a CAST to a pointer (`ActionSetCasts` puts one between an
/// integer sum and the access it addresses).
fn accessed_through(data: &Funcdata, addr: VarnodeId) -> Option<Rc<Datatype>> {
    let o = data.obank().get(data.lone_descend(addr)?)?;
    let value = match o.code() {
        OpCode::CPUI_LOAD if o.get_in(1) == Some(addr) => o.get_out()?,
        OpCode::CPUI_STORE if o.get_in(1) == Some(addr) => o.get_in(2)?,
        OpCode::CPUI_CAST => {
            let t = data.vbank().get(o.get_out()?)?.get_type();
            return (t.get_metatype() == type_metatype::TYPE_PTR).then(|| Rc::clone(t));
        }
        _ => return None,
    };
    let v = data.vbank().get(value)?;
    let spc = data.get_arch().manage().get_default_data_space()?;
    data.get_arch()
        .types()?
        .get_type_pointer(
            data.vbank().get(addr)?.get_size(),
            Rc::clone(v.get_type()),
            spc.get_word_size(),
        )
        .ok()
}

/// Does every reader of `vn`, through copies and joins, hand it to a RETURN as
/// the returned value?
fn only_returned(data: &Funcdata, vn: VarnodeId) -> bool {
    const LIMIT: usize = 32;
    let mut work = vec![vn];
    let mut seen: Vec<VarnodeId> = Vec::new();
    let mut returned = false;
    while let Some(cur) = work.pop() {
        if seen.contains(&cur) {
            continue;
        }
        if seen.len() >= LIMIT {
            return false;
        }
        seen.push(cur);
        let Some(v) = data.vbank().get(cur) else {
            return false;
        };
        for op in v.descend_iter() {
            let Some(o) = data.obank().get(op) else {
                return false;
            };
            match o.code() {
                OpCode::CPUI_RETURN if o.get_slot(cur) >= 1 => returned = true,
                OpCode::CPUI_INDIRECT if o.get_slot(cur) != 0 => return false,
                OpCode::CPUI_COPY | OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_INDIRECT => {
                    let Some(out) = o.get_out() else {
                        return false;
                    };
                    work.push(out);
                }
                _ => return false,
            }
        }
    }
    returned
}

/// The type this function reads the data at `off` at: the pointee of another
/// constant of the same value typed a pointer to a sized type, else the one
/// sized type the direct accesses that start at `off` agree on, else the one
/// unknown they are all read at.
fn known_pointee(
    data: &Funcdata,
    vn: VarnodeId,
    spc: &Rc<AddrSpace>,
    off: u64,
    size: i32,
) -> Option<Rc<Datatype>> {
    let sized = |t: &Rc<Datatype>| {
        !matches!(
            t.get_metatype(),
            type_metatype::TYPE_VOID
                | type_metatype::TYPE_UNKNOWN
                | type_metatype::TYPE_CODE
                | type_metatype::TYPE_SPACEBASE
        )
    };
    let cspc = Rc::clone(data.get_arch().manage().get_constant_space()?);
    let cstart = Address::new(Rc::clone(&cspc), off);
    let cend = Address::new(cspc, off.wrapping_add(1));
    for c in data.vbank().iter_loc_addr_range(&cstart, &cend) {
        let Some(w) = data.vbank().get(c) else {
            continue;
        };
        if c == vn || !w.is_constant() || w.get_offset() != off || w.get_size() != size {
            continue;
        }
        let t = w.get_type();
        if t.get_metatype() == type_metatype::TYPE_PTR
            && let Some(to) = t.get_ptr_to()
            && sized(&to)
        {
            return Some(to);
        }
    }
    let start = Address::new(Rc::clone(spc), off);
    let end = Address::new(Rc::clone(spc), off.wrapping_add(1));
    let mut found: Option<Rc<Datatype>> = None;
    let mut unknown: Option<Rc<Datatype>> = None;
    for d in data.vbank().iter_loc_addr_range(&start, &end) {
        let Some(w) = data.vbank().get(d) else {
            continue;
        };
        if w.is_constant() || w.get_offset() != off {
            continue;
        }
        let t = Rc::clone(w.get_temp_type().unwrap_or(w.get_type()));
        if !sized(&t) {
            match &unknown {
                _ if t.get_metatype() != type_metatype::TYPE_UNKNOWN => return None,
                None => unknown = Some(t),
                Some(u) if u.get_size() == t.get_size() => {}
                Some(_) => return None,
            }
            continue;
        }
        match &found {
            None => found = Some(t),
            Some(f) if f.type_order(&t).map(|o| o == 0).unwrap_or(false) => {}
            Some(_) => return None,
        }
    }
    found.or(unknown)
}
