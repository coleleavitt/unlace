//! (unlace) gcc -O0's `call g; leave; ret` returns `g`'s result (P4).
//!
//! `call g; ret` is what both `void f(void) { g(); }` and `T f(void) { return
//! g(); }` compile to, so upstream's `ancestorOpUse` refuses a call's result as
//! a return value ("a call is never a good indication of a single op use"), and
//! a single-function decompile of bash's `command_errstr` (`return
//! gettext(cmd_error_table[code]);`) printed `void` and dropped the string.
//!
//! gcc at -O0 tells the two apart. A function that returns nothing ends its
//! body with a `nop` before the epilogue (`call g; nop; leave; ret`), and one
//! that returns the call's value goes straight to it (`call g; leave; ret`).
//! [`returns_call_result`] reads the instructions around each live RETURN: the
//! return value is the call's when the `ret` (`c3`) follows a `leave` (`c9`)
//! that follows the call itself, with no byte between. `leave` is gcc's
//! epilogue for a frame it adjusted; clang does not emit it, so clang's
//! `call g; add $16,%rsp; pop %rbp; ret`, the same for both sources, is not
//! read.

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// x86 `leave`.
const LEAVE: u8 = 0xc9;
/// x86 near `ret`.
const RET: u8 = 0xc3;

/// Is the return trial `[addr, addr+size)` in `slot` handed, at every live
/// RETURN, the result of a call whose callee declares a value there and that
/// the `leave; ret` epilogue directly follows?
pub fn returns_call_result(
    data: &Funcdata,
    return_ops: &[OpId],
    slot: int4,
    addr: &Address,
    size: int4,
) -> bool {
    if data.get_func_proto().is_output_locked()
        || !data
            .get_func_proto()
            .model()
            .possible_output_param(addr, size)
    {
        return false;
    }
    let mut live = return_ops
        .iter()
        .copied()
        .filter(|&r| {
            data.obank()
                .get(r)
                .is_some_and(|o| !o.is_dead() && o.get_halt_type() == 0)
        })
        .peekable();
    if live.peek().is_none() {
        return false;
    }
    live.all(|r| {
        let Some(ret) = data.obank().get(r) else {
            return false;
        };
        let Some(vn) = ret.get_in(slot) else {
            return false;
        };
        if !data
            .vbank()
            .get(vn)
            .is_some_and(|v| v.get_addr() == addr && v.get_size() == size)
        {
            return false;
        }
        let Some(call) = producing_call(data, vn) else {
            return false;
        };
        declares_value(data, call, addr, size) && leave_follows(data, call, ret.get_addr())
    })
}

/// The CALL whose output `vn` is, through COPYs and INDIRECTs that do not
/// create it.
fn producing_call(data: &Funcdata, mut vn: VarnodeId) -> Option<OpId> {
    for _ in 0..16 {
        let def = data.vbank().get(vn)?.get_def()?;
        let op = data.obank().get(def)?;
        match op.code() {
            OpCode::CPUI_CALL => return Some(def),
            OpCode::CPUI_COPY => vn = op.get_in(0)?,
            OpCode::CPUI_INDIRECT if !op.is_indirect_creation() => vn = op.get_in(0)?,
            _ => return None,
        }
    }
    None
}

/// Does the callee of `call` declare a non-`void` return value in exactly the
/// trial's storage?
fn declares_value(data: &Funcdata, call: OpId, addr: &Address, size: int4) -> bool {
    let Some(fc) = (0..data.num_calls())
        .map(|i| data.get_call_specs(i))
        .find(|fc| fc.get_op() == call)
    else {
        return false;
    };
    let out = fc.proto().get_output();
    out.get_type()
        .is_some_and(|t| t.get_metatype() != crate::dtype::type_metatype::TYPE_VOID)
        && out.get_address() == *addr
        && out.get_size() == size
}

/// Is `call` an x86 direct call (`e8 rel32`, or `ff 15 disp32` through the GOT
/// under `-fno-plt`) followed with no byte between by `leave` and the `ret` at
/// `ret`?
fn leave_follows(data: &Funcdata, call: OpId, ret: &Address) -> bool {
    let Some(at) = data.obank().get(call).map(|o| o.get_addr().clone()) else {
        return false;
    };
    if at.get_space().map(|s| s.get_index()) != ret.get_space().map(|s| s.get_index()) {
        return false;
    }
    let arch = data.get_arch();
    let mut head = [0u8; 2];
    if arch.loader_fill(&mut head, &at).is_err() {
        return false;
    }
    let Some(len) = direct_call_length(head) else {
        return false;
    };
    let leave = at.get_offset().wrapping_add(len);
    if leave.wrapping_add(1) != ret.get_offset() {
        return false;
    }
    let mut tail = [0u8; 2];
    arch.loader_fill(&mut tail, &(&at + len as i64)).is_ok() && tail == [LEAVE, RET]
}

/// The length of the x86 direct call whose first two bytes are `head`.
fn direct_call_length(head: [u8; 2]) -> Option<u64> {
    match head {
        [0xe8, _] => Some(5),
        [0xff, 0x15] => Some(6),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::direct_call_length;

    #[test]
    fn a_direct_call_is_read_by_its_opcode_and_an_indirect_one_is_not() {
        assert_eq!(direct_call_length([0xe8, 0x00]), Some(5));
        assert_eq!(direct_call_length([0xff, 0x15]), Some(6));
        assert_eq!(direct_call_length([0xff, 0xd0]), None);
        assert_eq!(direct_call_length([0x90, 0xc9]), None);
    }
}
