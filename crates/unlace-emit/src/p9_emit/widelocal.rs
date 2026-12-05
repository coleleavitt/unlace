//! Scalar declarations for inferred sixteen-byte register temporaries.
//!
//! A sixteen-byte temporary the body only combines as a number (`ZEXT816`, `SEXT816`, a
//! multiply, a compare) is declared `unsigned __int128`: the byte array the type recovery
//! gives an oversize unknown cannot be assigned or multiplied in C.

use crate::context::{HighVariableId, VarnodeId};
use crate::dtype::type_metatype;
use crate::funcdata::Funcdata;
use unlace_num::opcodes::OpCode;

#[doc(hidden)]
pub fn scalar_bits(fd: &Funcdata, high: HighVariableId) -> bool {
    let Some(h) = fd.high_bank().get(high) else {
        return false;
    };
    if h.num_instances() == 0 || h.unlace_symbol_type().is_some() {
        return false;
    }
    (0..h.num_instances()).all(|i| {
        let vn = h.get_instance(i);
        let Some(v) = fd.vbank().get(vn) else {
            return false;
        };
        if v.get_size() != 16
            || v.is_input()
            || v.is_persist()
            || v.is_addr_tied()
            || v.is_type_lock()
            || !byte_array(fd, vn)
            || !scalar_source(fd, vn, high)
        {
            return false;
        }
        v.descend_iter().all(|op| {
            fd.obank().get(op).is_some_and(|o| {
                matches!(
                    o.code(),
                    OpCode::CPUI_SUBPIECE
                        | OpCode::CPUI_COPY
                        | OpCode::CPUI_MULTIEQUAL
                        | OpCode::CPUI_INT_AND
                        | OpCode::CPUI_INT_OR
                        | OpCode::CPUI_INT_XOR
                        | OpCode::CPUI_INT_ADD
                        | OpCode::CPUI_INT_SUB
                        | OpCode::CPUI_INT_MULT
                        | OpCode::CPUI_INT_NEGATE
                        | OpCode::CPUI_INT_2COMP
                        | OpCode::CPUI_INT_LEFT
                        | OpCode::CPUI_INT_RIGHT
                        | OpCode::CPUI_INT_SRIGHT
                        | OpCode::CPUI_INT_EQUAL
                        | OpCode::CPUI_INT_NOTEQUAL
                        | OpCode::CPUI_INT_LESS
                        | OpCode::CPUI_INT_LESSEQUAL
                        | OpCode::CPUI_INT_SLESS
                        | OpCode::CPUI_INT_SLESSEQUAL
                )
            })
        })
    })
}

fn byte_array(fd: &Funcdata, vn: VarnodeId) -> bool {
    fd.vbank().get(vn).is_some_and(|v| {
        let ty = v.get_type();
        ty.get_metatype() == type_metatype::TYPE_ARRAY
            && ty.get_array_base().is_some_and(|e| {
                e.get_size() == 1 && e.get_metatype() == type_metatype::TYPE_UNKNOWN
            })
    })
}

/// False when the definition prints as an array value, which C would convert to
/// a pointer before assigning it to an integer.
fn scalar_source(fd: &Funcdata, vn: VarnodeId, high: HighVariableId) -> bool {
    let Some(def) = fd
        .vbank()
        .get(vn)
        .and_then(|v| v.get_def())
        .and_then(|d| fd.obank().get(d))
    else {
        return true;
    };
    match def.code() {
        OpCode::CPUI_LOAD => false,
        OpCode::CPUI_COPY => def
            .get_in(0)
            .and_then(|i| fd.vbank().get(i))
            .is_none_or(|i| {
                i.is_constant()
                    || i.get_high() == Some(high)
                    || i.get_type().get_metatype() != type_metatype::TYPE_ARRAY
            }),
        _ => true,
    }
}
