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
//! read. A gcc frame it never adjusted ends `pop %rbp; ret` instead, which
//! clang's frames share, so that form is read only in an image the loader
//! found GCC built (`image_gcc`), and so is a callee with no recovered
//! prototype, whose call declares nothing.

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::dtype::type_class;
use crate::funcdata::Funcdata;

/// x86 `leave`.
const LEAVE: u8 = 0xc9;
/// x86-64 `pop %rbp`.
const POP_RBP: u8 = 0x5d;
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

/// The function's output model's first general-purpose register (`rax`),
/// whole.
fn result_register(data: &Funcdata) -> Option<(Address, int4)> {
    let model = data.get_func_proto().model();
    let entry = model
        .output()
        .get_entry()
        .iter()
        .find(|e| e.get_type() == type_class::TYPECLASS_GENERAL)?;
    Some((
        Address::new(std::rc::Rc::clone(entry.get_space()), entry.get_base()),
        entry.get_size(),
    ))
}

/// Give every RETURN a read of the result register, and the function a return
/// trial there, when each of them ends gcc's `call g; leave|pop %rbp; ret`
/// with no `nop` and `g`'s output is not locked. Heritage visits only a range
/// some op names, and `mov $5,%edi; call get_path; pop %rbp; ret` names no
/// return register, so the trial [`returns_call_result`] takes would not exist
/// (and where only `eax` is named, it would be as narrow as that). Planted only
/// in an image the loader found GCC built, under an unlocked output, and where
/// no other rule planted a read there.
pub fn plant(data: &mut Funcdata) {
    if !data.get_arch().image_gcc
        || data.get_active_output().is_none()
        || data.get_func_proto().is_output_locked()
        || data.num_calls() == 0
    {
        return;
    }
    let Some((addr, size)) = result_register(data) else {
        return;
    };
    if crate::voidret::planted_overlaps(data, &addr, size) {
        return;
    }
    let rets: Vec<OpId> = data
        .obank()
        .iter_code(OpCode::CPUI_RETURN)
        .filter(|&r| {
            data.obank()
                .get(r)
                .is_some_and(|o| !o.is_dead() && o.get_halt_type() == 0)
        })
        .collect();
    let calls: Vec<OpId> = (0..data.num_calls())
        .map(|i| data.get_call_specs(i))
        .filter(|fc| !fc.proto().is_output_locked())
        .map(|fc| fc.get_op())
        .collect();
    let every = !rets.is_empty()
        && rets.iter().all(|&r| {
            let Some(at) = data.obank().get(r).map(|o| o.get_addr().clone()) else {
                return false;
            };
            calls.iter().any(|&c| leave_follows(data, c, &at))
        });
    if every {
        crate::voidret::plant_piece(data, addr, size);
    }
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
            OpCode::CPUI_INDIRECT => {
                // A callee with no prototype yet may write the register: the
                // value after its call, created there or carried across it, is
                // what the call left, and the INDIRECT names that call.
                let iop = data.vbank().get(op.get_in(1)?)?;
                let effect = OpId::from(slotmap::KeyData::from_ffi(iop.get_offset()));
                let is_call = data
                    .obank()
                    .get(effect)
                    .is_some_and(|c| c.code() == OpCode::CPUI_CALL);
                if is_call && (op.is_indirect_creation() || !output_locked(data, effect)) {
                    return Some(effect);
                }
                if op.is_indirect_creation() {
                    return None;
                }
                vn = op.get_in(0)?;
            }
            _ => return None,
        }
    }
    None
}

/// Is the output of the callee `call` names locked (declared or recovered)?
/// A call with no spec counts as locked: nothing about it is open.
fn output_locked(data: &Funcdata, call: OpId) -> bool {
    (0..data.num_calls())
        .map(|i| data.get_call_specs(i))
        .find(|fc| fc.get_op() == call)
        .is_none_or(|fc| fc.proto().is_output_locked())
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
    if !fc.proto().is_output_locked() {
        // A callee whose return is not known yet (a function of this image
        // that is not recovered first) declares nothing, so the epilogue is
        // the only evidence: read it only where the loader found GCC built
        // the image. It kills every return register, and the epilogue tells
        // that a value is returned, not which: take the model's first
        // general-purpose return register, whole (`rax`).
        if !data.get_arch().image_gcc {
            return false;
        }
        return result_register(data).is_some_and(|(a, s)| a == *addr && s == size);
    }
    let out = fc.proto().get_output();
    out.get_type()
        .is_some_and(|t| t.get_metatype() != crate::dtype::type_metatype::TYPE_VOID)
        && out.get_address() == *addr
        && out.get_size() == size
}

/// Is `call` an x86 direct call (`e8 rel32`, or `ff 15 disp32` through the GOT
/// under `-fno-plt`) followed with no byte between by gcc's frame epilogue
/// ([`frame_epilogue`]) and the `ret` at `ret`?
fn leave_follows(data: &Funcdata, call: OpId, ret: &Address) -> bool {
    let Some(at) = data.obank().get(call).map(|o| o.get_addr().clone()) else {
        return false;
    };
    if at.get_space().map(|s| s.get_index()) != ret.get_space().map(|s| s.get_index()) {
        return false;
    }
    let arch = data.get_arch();
    let mut head = [0u8; 2];
    if !arch.x86_image || arch.loader_fill(&mut head, &at).is_err() {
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
    arch.loader_fill(&mut tail, &(&at + len as i64)).is_ok() && frame_epilogue(tail, arch.image_gcc)
}

/// Are `tail` the two bytes of gcc's frame epilogue: `leave; ret`, or, in an
/// image the loader found GCC built (`gcc`), `pop %rbp; ret` too? gcc -O0 pops
/// `rbp` alone when it never moved `rsp`, and still puts its `nop` before that
/// epilogue in a `void` function; clang's `pop %rbp; ret` ends both sources
/// alike, so it is read only where clang is ruled out.
fn frame_epilogue(tail: [u8; 2], gcc: bool) -> bool {
    tail == [LEAVE, RET] || (gcc && tail == [POP_RBP, RET])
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
    use super::{direct_call_length, frame_epilogue};

    #[test]
    fn a_direct_call_is_read_by_its_opcode_and_an_indirect_one_is_not() {
        assert_eq!(direct_call_length([0xe8, 0x00]), Some(5));
        assert_eq!(direct_call_length([0xff, 0x15]), Some(6));
        assert_eq!(direct_call_length([0xff, 0xd0]), None);
        assert_eq!(direct_call_length([0x90, 0xc9]), None);
    }

    #[test]
    fn pop_rbp_is_read_as_the_epilogue_only_in_a_gcc_image() {
        assert!(frame_epilogue([0xc9, 0xc3], false));
        assert!(frame_epilogue([0xc9, 0xc3], true));
        assert!(frame_epilogue([0x5d, 0xc3], true));
        assert!(!frame_epilogue([0x5d, 0xc3], false));
        // gcc's `void` mark: the `nop` before the epilogue.
        assert!(!frame_epilogue([0x90, 0xc9], true));
        assert!(!frame_epilogue([0x90, 0x5d], true));
    }
}
