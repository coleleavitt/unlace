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
//! destination is `rax` ([`register_move_into_rax`]) and used as a pointer only
//! ([`addresses_only`]), or by a `lea disp32(%rip),%rax` of a fixed object
//! ([`rip_lea_into_rax`]: clang -O0 ends `return str2;` with a fresh `lea`)
//! that the function reads as nothing but an indexed array ([`returned_array`]). A load into `rax` is not a move: gcc -O0 reloads a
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
    // A register move into `rax` settles it alone; a `lea` of a fixed object only
    // when every value the RETURNs hand back is that address and the function
    // uses it as nothing but an array it indexes ([`returned_array`]).
    let (mut moved, mut lea, mut other) = (false, false, false);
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
            OpCode::CPUI_COPY => {
                let mut bytes = [0u8; 3];
                let fixed = op
                    .get_in(0)
                    .and_then(|i| data.vbank().get(i))
                    .is_some_and(|i| i.is_constant());
                let read = data
                    .get_arch()
                    .loader_fill(&mut bytes, op.get_addr())
                    .is_ok();
                if read && register_move_into_rax(&bytes) && addresses_only(data, vn) {
                    moved = true;
                } else if read && fixed && rip_lea_into_rax(&bytes) && returned_array(data, vn) {
                    lea = true;
                } else {
                    other = true;
                }
            }
            _ => other = true,
        }
    }
    moved || (lea && !other)
}

/// Is the fixed address `vn` an array the function returns: does nothing read
/// it but the RETURN, the copies and joins that carry it there, flag
/// computations no one reads, and sums with a computed index (`str2[j]`)? A
/// copy into a global is a store of the address, not a carry to the RETURN:
/// `void remember(void) { saved = array; }` leaves the address in `rax` too.
///
/// clang -O0 ends `return str2;` with a fresh `lea str2(%rip),%rax`, and clang
/// -O2 ends `static char str2[100]; ...; str2[j] = '\0'; return str2;` with
/// `lea str2(%rip),%rax; movb $0,(%rcx,%rax); ret`. A `void` function that
/// stores a scalar global ends `lea w4(%rip),%rax; mov %rcx,(%rax); ret` at
/// clang -O0 -fPIC: an address loaded or stored through itself, or at a fixed
/// offset, is a base the function computed for itself, and C returns a static
/// buffer far more often than the address of a scalar. A `void` function that
/// indexes a global array and leaves its address in `rax` reads as
/// returning it; dmesg's `lea table(%rip),%rax;
/// mov %edi,0x8b8(%rax,%rdx,4)` stays `void` because its other RETURNs hand
/// back other values.
fn returned_array(data: &Funcdata, vn: VarnodeId) -> bool {
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = vec![vn];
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
            let computed = |k: i32| {
                op.get_in(k)
                    .and_then(|i| data.vbank().get(i))
                    .is_some_and(|i| !i.is_constant())
            };
            match op.code() {
                OpCode::CPUI_RETURN => {}
                OpCode::CPUI_INDIRECT if op.get_in(0) == Some(vn) => stack.extend(op.get_out()),
                OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_COPY => {
                    let out = op.get_out();
                    if out
                        .and_then(|o| data.vbank().get(o))
                        .is_none_or(|o| o.is_persist())
                    {
                        return false;
                    }
                    stack.extend(out)
                }
                // `(%rcx,%rax,1)`: the scale-1 product of an addressing mode.
                OpCode::CPUI_INT_MULT
                    if op
                        .get_in(1)
                        .and_then(|c| data.vbank().get(c))
                        .is_some_and(|c| c.is_constant() && c.get_offset() == 1) =>
                {
                    stack.extend(op.get_out())
                }
                OpCode::CPUI_INT_ADD | OpCode::CPUI_PTRADD
                    if (op.get_in(0) == Some(vn) && computed(1))
                        || (op.get_in(1) == Some(vn) && computed(0)) => {}
                _ if unread(data, reader) => {}
                _ => return false,
            }
        }
    }
    true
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
                _ if unread(data, reader) => {}
                _ => return false,
            }
        }
    }
    addressed
}

/// The most ops [`unread`] follows from one flag computation.
const MAX_UNREAD: usize = 32;

/// Is `op` a pure computation whose result nothing reads, directly or through
/// further pure computations? The flags an x86 `add $1,%rax` sets (`CF`, `OF`,
/// `SF`, `ZF`, and `PF` through `POPCOUNT(rax & 0xff)`, whose temporary
/// heritage splits and joins again with SUBPIECE and PIECE, and which a loop
/// carries in a MULTIEQUAL until dead code goes) are computed from the pointer
/// it steps whether or not a branch tests them; a flag no one reads is no
/// compare.
fn unread(data: &Funcdata, op: OpId) -> bool {
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = vec![op];
    while let Some(op) = stack.pop() {
        if !seen.insert(op) {
            continue;
        }
        if seen.len() > MAX_UNREAD {
            return false;
        }
        let Some(o) = data.obank().get(op) else {
            return false;
        };
        let pure = matches!(
            o.code(),
            OpCode::CPUI_INT_CARRY
                | OpCode::CPUI_INT_SCARRY
                | OpCode::CPUI_INT_SBORROW
                | OpCode::CPUI_INT_EQUAL
                | OpCode::CPUI_INT_NOTEQUAL
                | OpCode::CPUI_INT_LESS
                | OpCode::CPUI_INT_LESSEQUAL
                | OpCode::CPUI_INT_SLESS
                | OpCode::CPUI_INT_SLESSEQUAL
                | OpCode::CPUI_INT_AND
                | OpCode::CPUI_INT_OR
                | OpCode::CPUI_INT_XOR
                | OpCode::CPUI_INT_ZEXT
                | OpCode::CPUI_INT_SEXT
                | OpCode::CPUI_SUBPIECE
                | OpCode::CPUI_PIECE
                | OpCode::CPUI_MULTIEQUAL
                | OpCode::CPUI_COPY
                | OpCode::CPUI_POPCOUNT
                | OpCode::CPUI_BOOL_NEGATE
                | OpCode::CPUI_BOOL_AND
                | OpCode::CPUI_BOOL_OR
                | OpCode::CPUI_BOOL_XOR
        );
        let Some(out) = o.get_out().and_then(|v| data.vbank().get(v)) else {
            return false;
        };
        if !pure || out.is_persist() {
            return false;
        }
        stack.extend(out.descend_iter());
    }
    true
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

/// Do `bytes` open `lea disp32(%rip),%rax` (REX.W `8d /r`, ModRM `05`): the
/// address of a fixed object materialized in `rax`?
fn rip_lea_into_rax(bytes: &[u8; 3]) -> bool {
    *bytes == [0x48, 0x8d, 0x05]
}

#[cfg(test)]
mod tests {
    use super::{register_move_into_rax, rip_lea_into_rax};

    #[test]
    fn a_rip_relative_lea_into_rax_is_told_from_other_leas() {
        // lea 0x2e8f(%rip),%rax
        assert!(rip_lea_into_rax(&[0x48, 0x8d, 0x05]));
        // lea 0x2e8f(%rip),%rcx; lea (%rdi,%rsi,1),%rax; lea 0x2e8f(%rip),%r8
        assert!(!rip_lea_into_rax(&[0x48, 0x8d, 0x0d]));
        assert!(!rip_lea_into_rax(&[0x48, 0x8d, 0x04]));
        assert!(!rip_lea_into_rax(&[0x4c, 0x8d, 0x05]));
    }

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
