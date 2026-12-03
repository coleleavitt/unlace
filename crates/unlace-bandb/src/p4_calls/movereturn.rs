//! (unlace) A register-to-register move into the return register that reaches
//! the RETURN is the return value (P4).
//!
//! `int *f(int *a, int n, int *b, int m, int *res) { ...copy into res...; return
//! res; }` compiles at gcc -O1 to `mov %r8,%rax` at the top, and the second loop
//! addresses `res` through `rax`. `_stpcpy`'s empty-string path at gcc -O2 is
//! `mov %rdi,%rax; movb $0,(%rax); ret`. Upstream's `ancestorOpUse` follows the
//! COPY back to the incoming register, finds it addressing memory, and refuses
//! it with `onlyOpUse` as a parameter passed through in a register; both printed
//! `void`.
//!
//! The move is the evidence. `rax` carries no argument on x86-64, and a
//! compiler that wants a pointer it already holds in `rdi` or `r8` addresses
//! through that register; it copies the value into `rax`, and keeps it there to
//! the `ret`, because the function returns it. [`returns_moved_value`] marks the
//! return trial active when, through MULTIEQUALs, INDIRECTs that do not create
//! it, and the PIECEs (past their constant pieces) and SUBPIECEs that move its
//! bytes, every value reaching
//! the live RETURNs is written by the function (none is its incoming register
//! or an unknown call's effect), and at least one
//! is written by a 64-bit `mov` between general-purpose registers whose
//! destination is `rax` ([`register_move_into_rax`]) and is used as a pointer
//! only ([`addresses_only`]). A load into `rax` is not a move: gcc -O0 reloads a
//! spilled pointer with `mov -0x8(%rbp),%rax` to store through it in `void`
//! functions too. Nor is clang's `mov %esi,%eax`, the zero extension of a loop
//! bound, which a `float` function leaves in `rax`.

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// The most Varnodes one walk visits.
const MAX_FOLLOWED: usize = 256;

/// Is the return trial `[addr, addr+size)` in `slot` handed, at every live
/// RETURN, a value the function wrote, at least one of them by a register move
/// into `rax`?
pub fn returns_moved_value(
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
    let live: Vec<OpId> = return_ops
        .iter()
        .copied()
        .filter(|&r| {
            data.obank()
                .get(r)
                .is_some_and(|o| !o.is_dead() && o.get_halt_type() == 0)
        })
        .collect();
    if live.is_empty() {
        return false;
    }
    let mut stack = Vec::new();
    for &r in &live {
        let Some(vn) = data.obank().get(r).and_then(|o| o.get_in(slot)) else {
            return false;
        };
        if !data
            .vbank()
            .get(vn)
            .is_some_and(|v| v.get_addr() == addr && v.get_size() == size)
        {
            return false;
        }
        stack.push(vn);
    }
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut moved = false;
    while let Some(vn) = stack.pop() {
        if !seen.insert(vn) {
            continue;
        }
        if seen.len() > MAX_FOLLOWED {
            return false;
        }
        let Some(def) = data.vbank().get(vn).and_then(|v| v.get_def()) else {
            return false;
        };
        let Some(op) = data.obank().get(def) else {
            return false;
        };
        match op.code() {
            OpCode::CPUI_MULTIEQUAL => {
                stack.extend((0..op.num_input()).filter_map(|i| op.get_in(i)))
            }
            OpCode::CPUI_INDIRECT if op.is_indirect_creation() => return false,
            OpCode::CPUI_INDIRECT => stack.extend(op.get_in(0)),
            // Moved bytes, not computed ones: `int` from `puts` under the
            // upper half of `rax` a call killed is still that call's effect.
            OpCode::CPUI_PIECE => stack.extend(
                [op.get_in(0), op.get_in(1)]
                    .into_iter()
                    .flatten()
                    .filter(|&p| data.vbank().get(p).is_some_and(|p| !p.is_constant())),
            ),
            OpCode::CPUI_SUBPIECE => stack.extend(op.get_in(0)),
            OpCode::CPUI_COPY if !moved => {
                let mut bytes = [0u8; 3];
                moved = data
                    .get_arch()
                    .loader_fill(&mut bytes, op.get_addr())
                    .is_ok()
                    && register_move_into_rax(&bytes)
                    && addresses_only(data, vn);
            }
            _ => {}
        }
    }
    moved
}

/// Is `vn` used as a pointer and nothing else: it, or a sum or scaled index
/// computed from it, addresses at least one LOAD or STORE, and every other
/// reader is a RETURN or carries it on (MULTIEQUAL, COPY, an INDIRECT it is the
/// input of)? A compare, a value stored, a call argument or any other reader
/// refuses: a 64-bit bound or counter kept in `rax` is no pointer.
fn addresses_only(data: &Funcdata, vn: VarnodeId) -> bool {
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = vec![vn];
    let mut addressed = false;
    while let Some(vn) = stack.pop() {
        if !seen.insert(vn) {
            continue;
        }
        if seen.len() > MAX_FOLLOWED {
            return false;
        }
        let Some(v) = data.vbank().get(vn) else {
            return false;
        };
        for reader in v.descend_iter() {
            let Some(op) = data.obank().get(reader) else {
                return false;
            };
            match op.code() {
                OpCode::CPUI_RETURN => {}
                OpCode::CPUI_LOAD if op.get_in(1) == Some(vn) => addressed = true,
                OpCode::CPUI_STORE if op.get_in(1) == Some(vn) && op.get_in(2) != Some(vn) => {
                    addressed = true
                }
                OpCode::CPUI_INDIRECT if op.get_in(0) == Some(vn) => stack.extend(op.get_out()),
                OpCode::CPUI_MULTIEQUAL
                | OpCode::CPUI_COPY
                | OpCode::CPUI_INT_ADD
                | OpCode::CPUI_PTRADD
                | OpCode::CPUI_PTRSUB => stack.extend(op.get_out()),
                // `[rax + rdx*1]`: the scale-1 product of an addressing mode.
                OpCode::CPUI_INT_MULT
                    if op
                        .get_in(1)
                        .and_then(|c| data.vbank().get(c))
                        .is_some_and(|c| c.is_constant() && c.get_offset() == 1) =>
                {
                    stack.extend(op.get_out())
                }
                _ => return false,
            }
        }
    }
    addressed
}

/// Do `bytes` open an x86-64 `mov` between 64-bit general-purpose registers
/// whose destination is `rax`: REX.W `89 /r` with the destination in r/m, or
/// REX.W `8b /r` with it in reg, ModRM mode 3, the REX prefix not extending the
/// destination? A 32-bit `mov %esi,%eax` is the zero-extension idiom for a
/// bound or index, not a pointer.
fn register_move_into_rax(bytes: &[u8; 3]) -> bool {
    let [rex, op, modrm] = *bytes;
    if rex & 0xf8 != 0x48 || modrm >> 6 != 3 {
        return false;
    }
    let (rex_r, rex_b) = (rex & 0x4 != 0, rex & 0x1 != 0);
    match op {
        0x89 => modrm & 7 == 0 && !rex_b && ((modrm >> 3) & 7 != 0 || rex_r),
        0x8b => (modrm >> 3) & 7 == 0 && !rex_r && (modrm & 7 != 0 || rex_b),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::register_move_into_rax;

    #[test]
    fn a_register_move_into_rax_is_told_from_a_load_and_from_other_destinations() {
        // mov %rdi,%rax; mov %r8,%rax; mov %rdi,%rax (8b form)
        assert!(register_move_into_rax(&[0x48, 0x89, 0xf8]));
        assert!(register_move_into_rax(&[0x4c, 0x89, 0xc0]));
        assert!(register_move_into_rax(&[0x48, 0x8b, 0xc7]));
        // mov %esi,%eax: a 32-bit zero extension
        assert!(!register_move_into_rax(&[0x89, 0xf0, 0x00]));
        // mov -0x8(%rbp),%rax: a load
        assert!(!register_move_into_rax(&[0x48, 0x8b, 0x45]));
        // mov %rax,%rdi; mov %rdi,%r8; mov %rax,%rax
        assert!(!register_move_into_rax(&[0x48, 0x89, 0xc7]));
        assert!(!register_move_into_rax(&[0x49, 0x89, 0xf8]));
        assert!(!register_move_into_rax(&[0x48, 0x89, 0xc0]));
    }
}
