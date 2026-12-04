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
//! with a float-op result, or be returned in that float storage. The op, or
//! the float-register vote on the return, types the value, so the folded
//! constant prints as a float literal and not as its IEEE-754 bits. A return
//! counts because the register declares what it holds: clang -O3 returns
//! `-9999999.0` from `.rodata` on one path and a double loaded from a buffer on
//! the other, and the unfolded read left a global in the returned value, which
//! the vote refuses, so the function printed `unsigned long`. Any other use (an
//! integer op, a store, a call argument, whose callee may be untyped) leaves the
//! read to `option readonly`, and so does a read inside a type-locked symbol (a
//! table the user declared or asserted, `--assert 'data 0x2000 float values[3]'`),
//! which prints as that table's element.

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
                    float_evidence = true;
                }
                OpCode::CPUI_FLOAT_INT2FLOAT => return false,
                code if is_float_op(code) => float_evidence = true,
                _ => return false,
            }
        }
    }
    float_evidence
}

/// Remove the COPYs heritage put before each RETURN to carry the read-only
/// storage `vn` reads past the end of the function (`guardReturns`' persist
/// branch: `ram:2004 = COPY ram:2004`). The storage is never written, so it
/// still holds its value at exit; folding `vn` to its constant would turn each
/// such COPY into a store to the constant pool (`dat_2004 = -10000.0f;`).
pub fn drop_return_guards(data: &mut Funcdata, vn: VarnodeId) {
    let Some(v) = data.vbank().get(vn) else {
        return;
    };
    let (addr, size) = (v.get_addr().clone(), v.get_size());
    let guards: Vec<_> = v
        .descend_iter()
        .filter(|&op| {
            data.obank().get(op).is_some_and(|o| {
                o.code() == OpCode::CPUI_COPY
                    && o.get_in(0) == Some(vn)
                    && o.get_out()
                        .and_then(|out| data.vbank().get(out))
                        .is_some_and(|out| {
                            out.get_addr() == &addr
                                && out.get_size() == size
                                && out.is_addr_force()
                                && out.has_no_descend()
                        })
            })
        })
        .collect();
    for op in guards {
        data.op_destroy(op);
    }
}

/// The bits of `vn` when it is (a copy or a low-to-high lane of) an unwritten
/// read-only RAM Varnode: the bytes in the image are its run-time value.
///
/// `fabs(x)` and `-x` on SSE are `andps`/`xorps` with a 16-byte mask the
/// compiler parks in `.rodata`; the lift reads the mask whole and takes each
/// lane with a `SUBPIECE`, so the scalar lane is a piece of the read, not a
/// constant, and stays a global (`x & dat_2010`) when `option readonly` is off.
/// Only the sign-bit classifier ([`crate::ruleaction_8`]) asks: an `INT_AND`
/// or `INT_XOR` of a float value with these bits is a `FLOAT_ABS`/`FLOAT_NEG`
/// whatever `option readonly` says, because read-only bytes cannot change.
pub fn read_only_bits(data: &Funcdata, vn: VarnodeId) -> Option<(i32, u64)> {
    let size = data.vbank().get(vn)?.get_size();
    if !(1..=8).contains(&size) {
        return None;
    }
    // Walk to the read, accumulating the byte offset (least significant first).
    let mut cur = vn;
    let mut lsb: i64 = 0;
    for _ in 0..8 {
        let v = data.vbank().get(cur)?;
        let Some(def) = v.get_def() else {
            if !v.is_read_only() || v.is_constant() {
                return None;
            }
            let whole = v.get_size() as i64;
            if lsb < 0 || lsb + size as i64 > whole {
                return None;
            }
            let byte_off = if v.get_space().is_big_endian() {
                whole - lsb - size as i64
            } else {
                lsb
            };
            let addr = v.get_addr() + byte_off;
            let mut bytes = [0u8; 8];
            data.get_arch()
                .loader_fill(&mut bytes[..size as usize], &addr)
                .ok()?;
            let mut value: u64 = 0;
            if v.get_space().is_big_endian() {
                for b in &bytes[..size as usize] {
                    value = (value << 8) | *b as u64;
                }
            } else {
                for b in bytes[..size as usize].iter().rev() {
                    value = (value << 8) | *b as u64;
                }
            }
            return Some((size, value));
        };
        let o = data.obank().get(def)?;
        match o.code() {
            OpCode::CPUI_COPY => cur = o.get_in(0)?,
            OpCode::CPUI_SUBPIECE => {
                let k = data.vbank().get(o.get_in(1)?)?;
                if !k.is_constant() {
                    return None;
                }
                lsb += k.get_offset() as i64;
                cur = o.get_in(0)?;
            }
            _ => return None,
        }
    }
    None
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
