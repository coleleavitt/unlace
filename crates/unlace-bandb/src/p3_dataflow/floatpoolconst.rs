//! (unlace) A floating-point literal parked in read-only memory folds to its
//! value even with `option readonly` off.
//!
//! A compiler cannot encode a floating-point immediate on x86 (or most RISC
//! targets), so `x * 2.5` loads the 8 bytes of `2.5` from `.rodata`
//! (`mulsd .LC0(%rip), %xmm0`). Read-only memory cannot be written, so the bytes
//! in the image are the run-time value, and a read used only as a float is a
//! literal, not a global: it prints as `a0 * 2.5` instead of `a0 * dat_2008`.
//!
//! The read is followed through `COPY` and `MULTIEQUAL`. Every use reached must
//! be a floating-point operand, or the function's return through storage the
//! prototype model reserves for floating-point results (`XMM0` on x86-64), and
//! the value must meet a float op: as its operand, or through a phi merging it
//! with a float-op result. That op types the value, so the folded constant
//! prints as a float literal and not as its IEEE-754 bits. Any other use (an
//! integer op, a store, a call argument, whose callee may be untyped) leaves the
//! read to `option readonly`.

use unlace_num::opcodes::OpCode;

use crate::context::VarnodeId;
use crate::dtype::type_class;
use crate::funcdata::Funcdata;
use crate::ptrfromuse::is_float_op;

/// The Varnodes followed through copies and phis before giving up.
const MAX_VISIT: usize = 64;

/// Is `vn`, a read-only RAM Varnode of a floating-point width, read only as a
/// floating-point value?
pub fn read_only_as_float(data: &Funcdata, vn: VarnodeId, size: i32) -> bool {
    if !matches!(size, 4 | 8) {
        return false;
    }
    let mut stack = vec![vn];
    let mut seen = vec![vn];
    let mut float_evidence = false;
    while let Some(cur) = stack.pop() {
        let Some(v) = data.vbank().get(cur) else {
            return false;
        };
        for op in v.descend_iter() {
            let Some(o) = data.obank().get(op) else {
                return false;
            };
            match o.code() {
                OpCode::CPUI_COPY | OpCode::CPUI_MULTIEQUAL => {
                    let Some(out) = o.get_out() else {
                        return false;
                    };
                    if o.code() == OpCode::CPUI_MULTIEQUAL && merges_float_result(data, op) {
                        float_evidence = true;
                    }
                    if !seen.contains(&out) {
                        if seen.len() >= MAX_VISIT {
                            return false;
                        }
                        seen.push(out);
                        stack.push(out);
                    }
                }
                OpCode::CPUI_RETURN => {
                    if o.get_in(0) == Some(cur) || !returns_in_float_storage(data, cur) {
                        return false;
                    }
                }
                OpCode::CPUI_FLOAT_INT2FLOAT => return false,
                code if is_float_op(code) => float_evidence = true,
                _ => return false,
            }
        }
    }
    float_evidence
}

/// Does the phi `op` merge in the floating-point result of an op?
fn merges_float_result(data: &Funcdata, op: crate::context::OpId) -> bool {
    let Some(o) = data.obank().get(op) else {
        return false;
    };
    (0..o.num_input())
        .filter_map(|slot| o.get_in(slot))
        .filter_map(|input| data.vbank().get(input).and_then(|v| v.get_def()))
        .filter_map(|def| data.obank().get(def))
        .any(|def| {
            matches!(
                def.code(),
                OpCode::CPUI_FLOAT_ADD
                    | OpCode::CPUI_FLOAT_SUB
                    | OpCode::CPUI_FLOAT_MULT
                    | OpCode::CPUI_FLOAT_DIV
                    | OpCode::CPUI_FLOAT_NEG
                    | OpCode::CPUI_FLOAT_ABS
                    | OpCode::CPUI_FLOAT_SQRT
                    | OpCode::CPUI_FLOAT_INT2FLOAT
                    | OpCode::CPUI_FLOAT_FLOAT2FLOAT
                    | OpCode::CPUI_FLOAT_CEIL
                    | OpCode::CPUI_FLOAT_FLOOR
                    | OpCode::CPUI_FLOAT_ROUND
            )
        })
}

/// Is `vn`, returned by the function, in storage the prototype model's output
/// list reserves for floating-point results?
fn returns_in_float_storage(data: &Funcdata, vn: VarnodeId) -> bool {
    let Some(v) = data.vbank().get(vn) else {
        return false;
    };
    let (addr, size) = (v.get_addr(), v.get_size());
    data.get_func_proto()
        .model()
        .output()
        .get_entry()
        .iter()
        .any(|entry| {
            entry.get_type() == type_class::TYPECLASS_FLOAT
                && entry.justified_contain(addr, size) == 0
        })
}
