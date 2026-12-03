//! (unlace) An allocation that never escapes but reaches every RETURN is the
//! return value (P4).
//!
//! `int *f(int n) { int *p = malloc(n * 4); ...fill p[i]...; return p; }`
//! leaves `malloc`'s result in `rax` at the `ret`. Upstream's `ancestorOpUse`
//! refuses a value that comes straight from a call ("a call is never a good
//! indication of a single op use"), and `onlyOpUse` refuses one the function
//! loads or stores through, so the function was recovered `void` and its
//! callers lost the buffer. When the callers are decompiled too, `voidret` and
//! `callerreads` settle it; when `f` was inlined into every caller, nothing does.
//!
//! The function alone settles it here. A block a C allocator (`malloc`,
//! `calloc`, `realloc`, `strdup`, ...) or `operator new` returns must reach
//! someone, or it leaks: if the pointer is never stored as a value, never
//! handed to a call, and is used only to address memory, to be compared, or by
//! a RETURN, then the RETURN is where it goes. Compilers delete such an
//! allocation whose pointer never escapes at all, so one that survives was
//! returned. [`returns_alloc`] marks the return trial active when the
//! value at every live RETURN is, on every path, the output of such a call
//! whose pointer escapes nowhere else ([`unescaped`]).

use unlace_base::address::Address;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// The most Varnodes [`unescaped`] follows from one allocation.
const MAX_FOLLOWED: usize = 4096;

/// The C library's allocators and C++'s `operator new`, whose result is a
/// fresh block the caller owns.
const ALLOCATORS: [&str; 14] = [
    "malloc",
    "calloc",
    "realloc",
    "reallocarray",
    "aligned_alloc",
    "memalign",
    "valloc",
    "pvalloc",
    "strdup",
    "strndup",
    "_Znwm",
    "_Znam",
    "_ZnwmRKSt9nothrow_t",
    "_ZnamRKSt9nothrow_t",
];

fn allocator(name: &str) -> bool {
    let bare = name.strip_prefix('_').unwrap_or(name);
    ALLOCATORS.contains(&name) || ALLOCATORS.contains(&bare)
}

/// Is the return trial `[addr, addr+size)` in `slot` handed, at every live
/// RETURN, an allocation whose pointer escapes nowhere else?
pub fn returns_alloc(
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
    let mut checked = crate::fasthash::FxHashSet::default();
    live.all(|r| {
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
        let Some(results) = allocations(data, vn) else {
            return false;
        };
        results
            .into_iter()
            .all(|out| !checked.insert(out) || unescaped(data, out))
    })
}

/// The allocator outputs behind `root` when every path ends at one: its
/// definition, through MULTIEQUALs, COPYs and the INDIRECT effects of later
/// ops, is always a CALL to an [`allocator`] whose output is the same storage.
fn allocations(data: &Funcdata, root: VarnodeId) -> Option<Vec<VarnodeId>> {
    let size = data.vbank().get(root)?.get_size();
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = vec![root];
    let mut results = Vec::new();
    while let Some(vn) = stack.pop() {
        if !seen.insert(vn) {
            continue;
        }
        let v = data.vbank().get(vn)?;
        if v.get_size() != size {
            return None;
        }
        let def = v.get_def()?;
        let op = data.obank().get(def)?;
        match op.code() {
            OpCode::CPUI_MULTIEQUAL => {
                stack.extend((0..op.num_input()).filter_map(|i| op.get_in(i)))
            }
            OpCode::CPUI_COPY => stack.extend(op.get_in(0)),
            OpCode::CPUI_INDIRECT if !op.is_indirect_creation() => stack.extend(op.get_in(0)),
            OpCode::CPUI_CALL => {
                let named = (0..data.num_calls())
                    .map(|i| data.get_call_specs(i))
                    .find(|fc| fc.get_op() == def)
                    .is_some_and(|fc| allocator(fc.get_name()));
                if !named {
                    return None;
                }
                results.push(vn);
            }
            _ => return None,
        }
    }
    (!results.is_empty()).then_some(results)
}

/// Does the pointer `out` escape nowhere but a RETURN? Every Varnode derived
/// from it (copies, merges, sums, casts, and the integer arithmetic of a
/// strength-reduced loop, such as the `p * -1` of an end-pointer difference)
/// may address a LOAD or STORE, be compared or branched on, or reach a RETURN;
/// storing it or a derived value as a value (a STORE, or a copy into a global,
/// which heritage makes of a store to a fixed address), handing it to a call,
/// or any other use is an escape.
fn unescaped(data: &Funcdata, out: VarnodeId) -> bool {
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = vec![out];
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
                OpCode::CPUI_RETURN
                | OpCode::CPUI_CBRANCH
                | OpCode::CPUI_INT_EQUAL
                | OpCode::CPUI_INT_NOTEQUAL
                | OpCode::CPUI_INT_LESS
                | OpCode::CPUI_INT_LESSEQUAL
                | OpCode::CPUI_INT_SLESS
                | OpCode::CPUI_INT_SLESSEQUAL
                | OpCode::CPUI_INT_CARRY
                | OpCode::CPUI_INT_SCARRY
                | OpCode::CPUI_INT_SBORROW
                | OpCode::CPUI_POPCOUNT
                | OpCode::CPUI_LZCOUNT => {}
                OpCode::CPUI_LOAD => {}
                OpCode::CPUI_STORE if op.get_in(2) != Some(vn) => {}
                OpCode::CPUI_INDIRECT if op.get_in(0) == Some(vn) => stack.extend(op.get_out()),
                OpCode::CPUI_COPY
                | OpCode::CPUI_MULTIEQUAL
                | OpCode::CPUI_CAST
                | OpCode::CPUI_INT_ADD
                | OpCode::CPUI_INT_SUB
                | OpCode::CPUI_PTRADD
                | OpCode::CPUI_PTRSUB
                | OpCode::CPUI_INT_ZEXT
                | OpCode::CPUI_INT_SEXT
                | OpCode::CPUI_SUBPIECE
                | OpCode::CPUI_PIECE
                | OpCode::CPUI_INT_MULT
                | OpCode::CPUI_INT_2COMP
                | OpCode::CPUI_INT_NEGATE
                | OpCode::CPUI_INT_AND
                | OpCode::CPUI_INT_OR
                | OpCode::CPUI_INT_XOR
                | OpCode::CPUI_INT_LEFT
                | OpCode::CPUI_INT_RIGHT
                | OpCode::CPUI_INT_SRIGHT => {
                    // A copy into a global is a store as a value.
                    let out = op.get_out();
                    if out
                        .and_then(|o| data.vbank().get(o))
                        .is_some_and(|o| o.is_persist())
                    {
                        return false;
                    }
                    stack.extend(out)
                }
                _ => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::allocator;

    #[test]
    fn allocators_are_known_by_name_with_or_without_a_mach_o_underscore() {
        assert!(allocator("malloc"));
        assert!(allocator("_calloc"));
        assert!(allocator("_Znwm"));
        assert!(allocator("__Znam"));
        assert!(!allocator("free"));
        assert!(!allocator("memcpy"));
    }
}
