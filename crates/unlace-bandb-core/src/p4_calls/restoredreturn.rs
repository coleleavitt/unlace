//! (unlace) A register the function restores to its incoming value is not
//! returned (P4).
//!
//! clang keeps the stack 16-byte aligned around a call with a `push rax` before
//! it and a `pop rax` before the `ret`. A `double` function then leaves its
//! result in `xmm0` and back in `rax` whatever `rax` held at the push: its
//! caller's own value, or one of its own (clang -O3's `rate` pushes the loop
//! bound it kept in `rax`). Return
//! recovery scores each output trial once, in its first pass, while the stack
//! slot is still memory: `rax` at the RETURN is a LOAD, which AncestorRealistic
//! takes as a solid value, so the trial is active beside `xmm0`, and the output
//! fill-in chose `rax`: `return round(x * 100) / 100;` printed `unsigned long
//! f(int, int)`, returned an uninitialized `rax`, and dropped the division.
//! Upstream's AncestorRealistic refuses the same value once it is seen as the
//! incoming register: an input that cannot be a parameter is no result.
//!
//! [`drop_restored`] retires, once the trials are fully checked, an active
//! trial whose value at every live RETURN is the incoming value of its own
//! register, through copies, merges, the INDIRECTs a call carries it across,
//! and a frame slot every store to which writes that same incoming value or
//! the register itself (a one-byte `push` the RETURN's `pop` undoes), when that
//! register cannot be a parameter of the function's model. A register that is a possible parameter is a value the
//! function hands back (`return a0;` under a convention that passes it there),
//! and is left alone. A register pushed with a value of the function's own may
//! hold its result across the call, so that trial yields only where another
//! output trial is active.

use unlace_base::address::Address;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::fspec::ParamActive;
use crate::funcdata::Funcdata;

/// How many defining ops one RETURN input may be traced through.
const MAX_STEPS: usize = 64;

/// The incoming register `vn` is computed from and the constant offset it
/// adds, through copies and constant additions and subtractions.
fn frame_slot(data: &Funcdata, mut vn: VarnodeId) -> Option<(Address, i64)> {
    let mut off: i64 = 0;
    for _ in 0..MAX_STEPS {
        let v = data.vbank().get(vn)?;
        if v.is_input() {
            return Some((v.get_addr().clone(), off));
        }
        let op = data.obank().get(v.get_def()?)?;
        match op.code() {
            OpCode::CPUI_COPY => vn = op.get_in(0)?,
            OpCode::CPUI_INT_ADD => {
                off = off.wrapping_add(constant(data, op.get_in(1)?)?);
                vn = op.get_in(0)?;
            }
            OpCode::CPUI_INT_SUB => {
                off = off.wrapping_sub(constant(data, op.get_in(1)?)?);
                vn = op.get_in(0)?;
            }
            _ => return None,
        }
    }
    None
}

/// The signed value of the constant `vn`.
fn constant(data: &Funcdata, vn: VarnodeId) -> Option<i64> {
    let v = data.vbank().get(vn).filter(|v| v.is_constant())?;
    Some(unlace_base::address::sign_extend(
        v.get_offset() as i64,
        v.get_size() * 8 - 1,
    ))
}

/// Is `vn`, on every path, the incoming value of the `size`-byte register at
/// `addr`?
fn restored(
    data: &Funcdata,
    vn: VarnodeId,
    reg: (&Address, i32),
    seen: &mut Vec<VarnodeId>,
    steps: &mut usize,
    pushed: &mut bool,
) -> bool {
    if seen.contains(&vn) {
        return true;
    }
    if *steps == 0 {
        return false;
    }
    *steps -= 1;
    seen.push(vn);
    let Some(value) = data.vbank().get(vn) else {
        return false;
    };
    if value.is_input() {
        return value.get_addr() == reg.0 && value.get_size() == reg.1;
    }
    let Some(op) = value.get_def().and_then(|d| data.obank().get(d)) else {
        return false;
    };
    match op.code() {
        OpCode::CPUI_COPY => op
            .get_in(0)
            .is_some_and(|v| restored(data, v, reg, seen, steps, pushed)),
        OpCode::CPUI_INDIRECT if !op.is_indirect_creation() => op
            .get_in(0)
            .is_some_and(|v| restored(data, v, reg, seen, steps, pushed)),
        OpCode::CPUI_MULTIEQUAL => {
            op.num_input() > 0
                && (0..op.num_input()).all(|k| {
                    op.get_in(k)
                        .is_some_and(|v| restored(data, v, reg, seen, steps, pushed))
                })
        }
        OpCode::CPUI_LOAD => reloaded(data, op, reg, seen, steps, pushed),
        _ => false,
    }
}

/// Does the LOAD `op` read back a frame slot every store to which writes the
/// incoming value of `reg`? The slot is matched by hand, as return recovery
/// runs before the stack is renamed: the same incoming base register, constant
/// offset and width. A store that overlaps it any other way, or one through an
/// address that is not an incoming register plus a constant, refuses.
fn reloaded(
    data: &Funcdata,
    op: &crate::op::PcodeOp,
    reg: (&Address, i32),
    seen: &mut Vec<VarnodeId>,
    steps: &mut usize,
    pushed: &mut bool,
) -> bool {
    let Some(size) = op
        .get_out()
        .and_then(|o| data.vbank().get(o))
        .map(|o| i64::from(o.get_size()))
    else {
        return false;
    };
    let Some((base, off)) = op.get_in(1).and_then(|a| frame_slot(data, a)) else {
        return false;
    };
    let space_of = |o: &crate::op::PcodeOp| {
        o.get_in(0)
            .and_then(|c| data.vbank().get(c))
            .map(|c| c.get_offset())
    };
    let space = space_of(op);
    let mut stored = false;
    for id in data.obank().iter_code(OpCode::CPUI_STORE) {
        let Some(store) = data.obank().get(id).filter(|s| !s.is_dead()) else {
            continue;
        };
        let Some((b, o)) = store.get_in(1).and_then(|a| frame_slot(data, a)) else {
            return false;
        };
        let Some(value) = store.get_in(2) else {
            return false;
        };
        let width = data
            .vbank()
            .get(value)
            .map_or(0, |v| i64::from(v.get_size()));
        if b != base || o.wrapping_add(width) <= off || off.wrapping_add(size) <= o {
            continue;
        }
        if o != off || width != size || space_of(store) != space {
            return false;
        }
        if saved(data, value, reg) && push_pop(data, store, op) {
            *pushed = true;
        } else if !restored(data, value, reg, seen, steps, pushed) {
            return false;
        }
        stored = true;
    }
    stored
}

/// Are `store` and `load` a one-byte x86 `push` and `pop` of the same register
/// (`50+r`, `58+r`)? clang pushes and pops a register only to keep the stack
/// aligned around a call; a value the function keeps it spills with `mov`
/// (gcc -O0's `mov %rax,-0x8(%rbp)` ... `mov -0x8(%rbp),%rax` returns it).
fn push_pop(data: &Funcdata, store: &crate::op::PcodeOp, load: &crate::op::PcodeOp) -> bool {
    let arch = data.get_arch();
    let (mut push, mut pop) = ([0u8; 1], [0u8; 1]);
    arch.x86_image
        && arch.loader_fill(&mut push, store.get_addr()).is_ok()
        && arch.loader_fill(&mut pop, load.get_addr()).is_ok()
        && (0x50..=0x57).contains(&push[0])
        && pop[0] == push[0] + 8
}

/// Is `vn`, through copies (the `push` copies its operand to a temporary), the
/// register `reg` itself as the function holds it there?
fn saved(data: &Funcdata, mut vn: VarnodeId, reg: (&Address, i32)) -> bool {
    for _ in 0..MAX_STEPS {
        let Some(v) = data.vbank().get(vn).filter(|v| !v.is_constant()) else {
            return false;
        };
        if v.get_addr() == reg.0 && v.get_size() == reg.1 {
            return true;
        }
        match v.get_def().and_then(|d| data.obank().get(d)) {
            Some(op) if op.code() == OpCode::CPUI_COPY => match op.get_in(0) {
                Some(input) => vn = input,
                None => return false,
            },
            _ => return false,
        }
    }
    false
}

/// Retire each active output trial whose value at every live RETURN is the
/// incoming value of its own register, where that register cannot be a
/// parameter.
pub fn drop_restored(data: &Funcdata, active: &mut ParamActive, returns: &[OpId]) {
    let proto = data.get_func_proto();
    if proto.is_output_locked() || !proto.has_model() {
        return;
    }
    let live: Vec<OpId> = returns
        .iter()
        .copied()
        .filter(|&id| {
            data.obank()
                .get(id)
                .is_some_and(|o| !o.is_dead() && o.get_halt_type() == 0)
        })
        .collect();
    if live.is_empty() {
        return;
    }
    for i in 0..active.get_num_trials() {
        let trial = active.get_trial(i);
        if !trial.is_active() {
            continue;
        }
        let (addr, size, slot) = (
            trial.get_address().clone(),
            trial.get_size(),
            trial.get_slot(),
        );
        if proto.possible_input_param(&addr, size) {
            continue;
        }
        let mut pushed = false;
        let every = live.iter().all(|&id| {
            let mut seen = Vec::new();
            let mut steps = MAX_STEPS;
            data.obank()
                .get(id)
                .and_then(|o| o.get_in(slot))
                .is_some_and(|vn| {
                    restored(data, vn, (&addr, size), &mut seen, &mut steps, &mut pushed)
                })
        });
        // A register pushed and popped around a call keeps whatever it held, which
        // may be a value the function returns; it yields only to another result.
        let other = (0..active.get_num_trials()).any(|j| j != i && active.get_trial(j).is_active());
        if every && (!pushed || other) {
            active.get_trial_mut(i).mark_inactive();
        }
    }
}
