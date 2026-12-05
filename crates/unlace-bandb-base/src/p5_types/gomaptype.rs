//! **gomaptype** (option `gomaptypes`, issue #1142) -- type the result of a Go map
//! runtime call from the map descriptor it passes.
//!
//! ```text
//!   undefined16 v1;                            main.point *v1;
//!   v1 = runtime.mapaccess1_faststr            v1 = runtime.mapaccess1_faststr
//!       (&type:map[string]main.point,m,k);  -->     (&type:map[string]main.point,m,k);
//! ```
//!
//! `runtime.mapaccess1(t *maptype, h *hmap, key) unsafe.Pointer` returns the address of
//! the element slot for `key`, `runtime.mapaccess2` the same plus a presence flag, and
//! `runtime.mapassign` the slot to store into; the `_fast32`, `_fast64`, `_faststr`
//! and `_fast*ptr` variants take the same descriptor first. The descriptor is the map
//! type's `_type` record, which `gotypeglobals` names `type:map[K]V`, so the element type
//! `V` is a fact the binary states at the call. This module reads it from that name,
//! the way [`crate::gonewtype`] reads `type:main.Point`, and asserts it through the
//! per-call-site output type lock ([`crate::sitetypelock`]): the output is a pointer to
//! `V`. The map layout (old buckets or swiss groups, `GoImage::map_record`) does not
//! matter here: the name is the same under both.
//!
//! `V` resolves for a Go scalar (`bool`, `intN`, `uintN`, `float32/64`, `string`), a pointer to
//! one (`*main.T`, an unresolved pointee is `void *`) and a complete named record the
//! `gotypes` harvest interned. Anything else (an array, a slice, a map or a function
//! element, an ambiguous or incomplete record) refuses, so the lock never states less than
//! the binary does.
//!
//! The refusals of `gonewtype` apply as well: no output Varnode, an output that is not
//! one machine word (a `(ptr, bool)` register pair), a descriptor argument that is not a
//! constant address (or one COPY away), a constant not at the start of a `type:` symbol,
//! and an output SSA value joined through a phi with a value of other provenance.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::OpId;
use crate::dtype::{Datatype, TypeFactory, type_metatype};
use crate::funcdata::Funcdata;

/// The CALL input slot of the map descriptor: every map runtime entry takes it first.
const DESCRIPTOR_SLOT: int4 = 1;

/// Whether `name` is a Go map runtime entry that returns an element slot:
/// `runtime.mapaccess1*`, `runtime.mapaccess2*` and `runtime.mapassign*`. The suffix is held
/// to the plain alphanumerics and underscores of the `_fast32`/`_faststr` family, so
/// `runtime.mapassign_x.func1` and `runtime.mapaccess1_faststr.abi0`-style spellings refuse.
pub fn is_map_slot_call(name: &str) -> bool {
    ["runtime.mapaccess1", "runtime.mapaccess2", "runtime.mapassign"]
        .iter()
        .filter_map(|p| name.strip_prefix(p))
        .any(|rest| rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

/// The element spelling of a map type name `map[K]V` (`K` may itself contain brackets:
/// `map[[2]int]main.p`), or `None` when `name` is not a map spelling.
pub fn map_elem_spelling(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("map[")?;
    let mut depth = 1usize;
    for (i, b) in rest.bytes().enumerate() {
        match b {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    let elem = &rest[i + 1..];
                    return (!elem.is_empty()).then_some(elem);
                }
            }
            _ => {}
        }
    }
    None
}

/// Register a per-site output type lock for every qualifying map runtime call
/// (option `gomaptypes`). Idempotent.
pub fn contribute(data: &mut Funcdata) {
    if !data
        .get_arch()
        .unlace_options
        .get::<crate::gomaptype::GoMapTypes>()
        .0
    {
        return;
    }
    let mut sites: Vec<(Address, Rc<Datatype>)> = Vec::new();
    for i in 0..data.num_calls() {
        let fc = data.get_call_specs(i);
        if !is_map_slot_call(fc.get_name()) {
            continue;
        }
        if let Some(site) = resolve_site(data, fc.get_op()) {
            sites.push(site);
        }
    }
    for (addr, ct) in sites {
        data.get_override_mut().insert_output_typelock(addr, ct);
    }
}

/// Resolve one map CALL to `(call address, *V lock type)`, or refuse.
fn resolve_site(data: &Funcdata, op: OpId) -> Option<(Address, Rc<Datatype>)> {
    let o = data.obank().get(op)?;
    let out_vn = o.get_out()?;
    let out_size = data.vbank().get(out_vn)?.get_size();
    let desc = crate::gonewtype::descriptor_offset(data, o.get_in(DESCRIPTOR_SLOT)?)?;
    let arch = Rc::clone(data.get_arch());
    let spc = Rc::clone(arch.manage().get_default_data_space()?);
    let addr = Address::new(spc, desc);
    let (name, sym_off, _) = arch.name_for_global_varnode(&addr, 1, &Address::default())?;
    if sym_off != 0 {
        return None;
    }
    let elem_name = map_elem_spelling(name.strip_prefix("type:")?)?;
    let tlst = arch.types()?;
    let ptr_space = arch.manage().get_default_data_space()?;
    let wordsize = ptr_space.get_word_size();
    let ptr_width = ptr_space.get_addr_size() as int4;
    if out_size != ptr_width {
        return None;
    }
    let elem = elem_type(tlst, elem_name, ptr_width, wordsize, 4)?;
    if !data.site_value_is_pure(out_vn) {
        return None;
    }
    let ptr = tlst.get_type_pointer(out_size, elem, wordsize).ok()?;
    Some((o.get_addr().clone(), ptr))
}

/// The Go scalar a builtin spelling names, as a `(size, metatype)`.
fn builtin_scalar(spelled: &str, ptr_width: int4) -> Option<(int4, type_metatype)> {
    Some(match spelled {
        "bool" => (1, type_metatype::TYPE_BOOL),
        "int8" => (1, type_metatype::TYPE_INT),
        "int16" => (2, type_metatype::TYPE_INT),
        "int32" | "rune" => (4, type_metatype::TYPE_INT),
        "int64" => (8, type_metatype::TYPE_INT),
        "int" => (ptr_width, type_metatype::TYPE_INT),
        "uint8" | "byte" => (1, type_metatype::TYPE_UINT),
        "uint16" => (2, type_metatype::TYPE_UINT),
        "uint32" => (4, type_metatype::TYPE_UINT),
        "uint64" => (8, type_metatype::TYPE_UINT),
        "uint" | "uintptr" => (ptr_width, type_metatype::TYPE_UINT),
        "float32" => (4, type_metatype::TYPE_FLOAT),
        "float64" => (8, type_metatype::TYPE_FLOAT),
        _ => return None,
    })
}

/// The datatype of the element spelling `spelled`, or `None` when it names nothing the
/// type factory holds completely.
fn elem_type(
    tlst: &dyn TypeFactory,
    spelled: &str,
    ptr_width: int4,
    wordsize: u32,
    depth: u32,
) -> Option<Rc<Datatype>> {
    if let Some((size, meta)) = builtin_scalar(spelled, ptr_width) {
        return tlst.get_base(size, meta).ok();
    }
    if spelled == "string" {
        return complete_struct(tlst, "go.string");
    }
    if let Some(pointee) = spelled.strip_prefix('*') {
        let target = match depth.checked_sub(1) {
            Some(d) => elem_type(tlst, pointee, ptr_width, wordsize, d),
            None => None,
        }
        .or_else(|| tlst.get_type_void().ok())?;
        return tlst.get_type_pointer(ptr_width, target, wordsize).ok();
    }
    let name = crate::gonewtype::harvest_spelling(spelled);
    if name.is_empty() || tlst.unlace_is_ambiguous_go_type(name) {
        return None;
    }
    complete_struct(tlst, name)
}

/// The named record `name`, when the factory holds it complete.
fn complete_struct(tlst: &dyn TypeFactory, name: &str) -> Option<Rc<Datatype>> {
    let record = tlst.find_by_name(name).ok()??;
    (record.get_metatype() == type_metatype::TYPE_STRUCT && record.get_size() != 0)
        .then_some(record)
}

crate::unlace_flag!(
    /// (unlace `gomaptypes`) Type the result of a Go map runtime call
    /// (`runtime.mapaccess1*`, `mapaccess2*`, `mapassign*`) as a pointer to the element
    /// type its `type:map[K]V` descriptor argument names. Default off.
    GoMapTypes,
    "gomaptypes",
    "Go map element result typing",
    unset: false,
    shipped: false
);

#[cfg(test)]
#[path = "gomaptype/tests.rs"]
mod tests;
