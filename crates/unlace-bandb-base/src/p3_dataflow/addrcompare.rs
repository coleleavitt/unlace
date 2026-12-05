//! P3 stack-address comparison folding (unlace `addrcompare`).
//!
//! IDA's "Optimize away address comparisons" folds a comparison between the
//! addresses of distinct stack or global objects to a constant. This pass takes
//! the stack comparisons that the frame proves. An address is a stack address when
//! it is the function's spacebase value, or a `PTRSUB`/`INT_ADD` of that
//! spacebase with a constant, so two such addresses of one spacebase value are
//! that frame base plus two constants. They are equal exactly when the offsets
//! agree modulo the operand size, so `INT_EQUAL` folds to the match and
//! `INT_NOTEQUAL` to its negation. The ordering comparisons (`INT_LESS`,
//! `INT_LESSEQUAL`, `INT_SLESS`, `INT_SLESSEQUAL`) fold on the signed displacements
//! of the two offsets. That assumes the frame base plus both displacements does not
//! wrap the address space, which holds for any real frame but is not proved here.
//! Addresses from different spacebase values are not classified.
//!
//! A stack address compared for equality with a constant that is an address in the program
//! image (a global object: a byte the load image maps, or one a global symbol covers) is
//! never equal to it, because the stack never overlaps the image (unlace#1787). A constant
//! carries no pointer marker at P3, so the image is what proves it an address; the stack side
//! is what proves the other operand a pointer. Only `INT_EQUAL` and `INT_NOTEQUAL` fold:
//! the order of a stack address against a global one is a property of the process layout,
//! which the image does not decide.
//!
//! Gated by option `addrcompare` (default on). It runs from
//! [`ActionRangeFold`](crate::rangefold::ActionRangeFold), so the action
//! schedule is unchanged.

use unlace_base::address::{Address, calc_mask};
use unlace_base::types::{int4, uintb};
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

crate::unlace_flag!(
    /// (unlace) Fold equality between stack addresses of one frame (option `addrcompare`).
    /// See [`crate::addrcompare`].
    AddrCompare,
    "addrcompare",
    "stack-address equality folding",
    unset: true,
    shipped: false
);

/// The spacebase value an address is taken from, and the constant offset from it.
fn stack_address(data: &Funcdata, vn: VarnodeId) -> Option<(VarnodeId, uintb)> {
    let v = data.vbank().get(vn)?;
    if v.is_spacebase() {
        return Some((vn, 0));
    }
    let def = data.obank().get(v.get_def()?)?;
    if !matches!(def.code(), OpCode::CPUI_PTRSUB | OpCode::CPUI_INT_ADD) || def.num_input() != 2 {
        return None;
    }
    let base = def.get_in(0)?;
    let offset = data.vbank().get(def.get_in(1)?)?;
    if !data.vbank().get(base)?.is_spacebase() || !offset.is_constant() {
        return None;
    }
    Some((base, offset.get_offset()))
}

/// The signed displacement of a stack offset, read from `size` bytes.
fn displacement(offset: uintb, size: int4) -> i64 {
    let shift = 64 - 8 * size as u32;
    ((offset << shift) as i64) >> shift
}

/// Whether the pointer-sized constant `vn` is an address in the program image: the load image
/// maps its byte, or a global symbol covers it.
fn image_address(data: &Funcdata, vn: VarnodeId) -> bool {
    let Some(v) = data.vbank().get(vn).filter(|v| v.is_constant()) else {
        return false;
    };
    let arch = data.get_arch();
    let Some(space) = arch.manage().get_default_data_space() else {
        return false;
    };
    if v.get_size() != space.get_addr_size() as int4 {
        return false;
    }
    let addr = Address::new(space.clone(), v.get_offset() & calc_mask(v.get_size()));
    arch.get_load_image_value(&addr, 1).is_ok()
        || arch
            .query_container_global(&addr, 1, &Address::new_invalid())
            .is_some()
}

/// The value of a comparison of a stack address with an image address: never equal.
fn global_fold_value(data: &Funcdata, code: OpCode, a: VarnodeId, b: VarnodeId) -> Option<bool> {
    let differs = match code {
        OpCode::CPUI_INT_EQUAL => false,
        OpCode::CPUI_INT_NOTEQUAL => true,
        _ => return None,
    };
    let (stack, global) = if stack_address(data, a).is_some() {
        (a, b)
    } else {
        (b, a)
    };
    let width = data.vbank().get(stack)?.get_size();
    (stack_address(data, stack).is_some()
        && data.vbank().get(global)?.get_size() == width
        && image_address(data, global))
    .then_some(differs)
}

/// The value of a comparison between two stack addresses of one frame, when the offsets decide it,
/// or between a stack address and an image address.
fn fold_value(data: &Funcdata, op: OpId) -> Option<bool> {
    let o = data.obank().get(op)?;
    if o.num_input() != 2 {
        return None;
    }
    let (a, b) = (o.get_in(0)?, o.get_in(1)?);
    let (Some((base_a, off_a)), Some((base_b, off_b))) = (stack_address(data, a), stack_address(data, b))
    else {
        return global_fold_value(data, o.code(), a, b);
    };
    let size = data.vbank().get(a)?.get_size();
    if base_a != base_b || !(1..=8).contains(&size) {
        return None;
    }
    let (da, db) = (displacement(off_a, size), displacement(off_b, size));
    match o.code() {
        OpCode::CPUI_INT_EQUAL => Some((off_a.wrapping_sub(off_b) & calc_mask(size)) == 0),
        OpCode::CPUI_INT_NOTEQUAL => Some((off_a.wrapping_sub(off_b) & calc_mask(size)) != 0),
        OpCode::CPUI_INT_LESS | OpCode::CPUI_INT_SLESS => Some(da < db),
        OpCode::CPUI_INT_LESSEQUAL | OpCode::CPUI_INT_SLESSEQUAL => Some(da <= db),
        _ => None,
    }
}

/// Fold every decided equality between stack addresses; returns the count.
pub fn addrcompare_apply(data: &mut Funcdata) -> int4 {
    let ops: Vec<OpId> = data.obank().iter_alive().collect();
    let folds: Vec<(OpId, bool)> = ops
        .into_iter()
        .filter_map(|op| fold_value(data, op).map(|value| (op, value)))
        .collect();
    for &(op, value) in &folds {
        let k = data.new_constant(1, value as uintb);
        data.op_remove_input(op, 1);
        data.op_set_input(op, k, 0)
            .expect("addrcompare: set constant");
        data.op_set_opcode(op, crate::typeop::type_op_for(OpCode::CPUI_COPY));
    }
    folds.len() as int4
}

#[cfg(test)]
#[path = "addrcompare/tests.rs"]
mod tests;
