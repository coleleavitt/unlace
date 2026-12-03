//! (unlace) A block copy into the hidden result pointer that reaches the RETURN
//! is the return value (P4).
//!
//! A function returning a large value by memory takes the caller's buffer as a
//! hidden first argument and, on x86-64 System V and Windows, must hand the same
//! pointer back in `rax`. rustc's `fn deep_clone(&self) -> Self` builds the
//! value in its own frame and ends with `memcpy(sret, &local, 0x218)`, then
//! tears the frame down and returns: the pointer in `rax` is `memcpy`'s result.
//! Upstream's `ancestorOpUse` refuses a value that comes straight from a call,
//! so the function printed `void` and lost its result.
//!
//! The callee's contract is the evidence: `memcpy` and `memmove` return their
//! destination, so a result of one that reaches every RETURN untouched is the
//! destination pointer, and a destination that is the function's own first
//! incoming pointer is the hidden result pointer passed back.
//! [`returns_sret_copy`] marks the return trial active when the image is Rust
//! and, at every live RETURN, every value reaching it through MULTIEQUAL, COPY
//! and an INDIRECT that does not create it is the result of such a call whose
//! destination is, through the same moves, the function's incoming first
//! general-purpose argument register.
//!
//! Only rustc is read this way: it lowers a by-memory return as that final
//! copy from its frame, where C compilers build the value in place and hand the
//! pointer back with `mov %rdi,%rax` ([`crate::movereturn`]). gcc -O1, which
//! makes no sibling calls, ends a `void add_slash(char *path, const char *s)`
//! with `call strcat; add $8,%rsp; ret`, the same shape with nothing returned.

use unlace_base::address::Address;
use unlace_base::space::spacetype;
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{OpId, VarnodeId};
use crate::funcdata::Funcdata;

/// The most Varnodes one walk visits.
const MAX_FOLLOWED: usize = 256;

/// Is the return trial `[addr, addr+size)` in `slot` handed, at every live
/// RETURN, the result of a destination-returning copy into the function's own
/// first incoming pointer?
pub fn returns_sret_copy(
    data: &Funcdata,
    return_ops: &[OpId],
    slot: int4,
    addr: &Address,
    size: int4,
) -> bool {
    let proto = data.get_func_proto();
    if !data.get_arch().source_lang.is_rust()
        || proto.is_output_locked()
        || !proto.has_model()
        || !proto.model().possible_output_param(addr, size)
    {
        return false;
    }
    let writers: crate::fasthash::FxHashSet<OpId> = data
        .call_specs()
        .iter()
        .filter(|fc| block_copy(fc.get_name()))
        .map(|fc| fc.get_op())
        .collect();
    if writers.is_empty() {
        return false;
    }
    let Some(first) = first_argument_register(data) else {
        return false;
    };
    let mut roots = Vec::new();
    for &r in return_ops {
        let Some(o) = data.obank().get(r) else {
            continue;
        };
        if o.is_dead() || o.get_halt_type() != 0 {
            continue;
        }
        let Some(vn) = o.get_in(slot) else {
            return false;
        };
        if !data
            .vbank()
            .get(vn)
            .is_some_and(|v| v.get_addr() == addr && v.get_size() == size)
        {
            return false;
        }
        roots.push(vn);
    }
    if roots.is_empty() {
        return false;
    }
    let Some(calls) = producing_writers(data, roots, &writers) else {
        return false;
    };
    calls.into_iter().all(|call| {
        data.obank()
            .get(call)
            .and_then(|o| o.get_in(1))
            .is_some_and(|dest| reaches_input(data, dest, &first, size))
    })
}

/// Is `name` a block copy that returns its destination (`memcpy`, `memmove`,
/// with or without a Mach-O underscore, or their `_chk` forms)?
fn block_copy(name: &str) -> bool {
    let bare = name.strip_prefix('_').unwrap_or(name);
    ["memcpy", "memmove", "__memcpy_chk", "__memmove_chk"]
        .iter()
        .any(|&n| n == name || n == bare)
}

/// The first general-purpose register the function's model passes an argument
/// in: where the hidden result pointer arrives.
fn first_argument_register(data: &Funcdata) -> Option<Address> {
    let proto = data.get_func_proto();
    proto
        .model()
        .input()
        .get_entry()
        .iter()
        .find(|e| {
            e.get_type() == crate::dtype::type_class::TYPECLASS_GENERAL
                && e.get_space().get_type() == spacetype::IPTR_PROCESSOR
        })
        .map(|e| Address::new(std::rc::Rc::clone(e.get_space()), e.get_base()))
}

/// The `writers` CALLs behind `roots`: walking back through MULTIEQUAL, COPY
/// and an INDIRECT that does not create its output, every path must end at
/// one. `None` when a path ends anywhere else.
fn producing_writers(
    data: &Funcdata,
    roots: Vec<VarnodeId>,
    writers: &crate::fasthash::FxHashSet<OpId>,
) -> Option<Vec<OpId>> {
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = roots;
    let mut calls = Vec::new();
    while let Some(vn) = stack.pop() {
        if !seen.insert(vn) {
            continue;
        }
        if seen.len() > MAX_FOLLOWED {
            return None;
        }
        let def = data.vbank().get(vn)?.get_def()?;
        let op = data.obank().get(def)?;
        match op.code() {
            OpCode::CPUI_MULTIEQUAL => {
                stack.extend((0..op.num_input()).filter_map(|i| op.get_in(i)))
            }
            OpCode::CPUI_COPY => stack.extend(op.get_in(0)),
            OpCode::CPUI_INDIRECT if !op.is_indirect_creation() => stack.extend(op.get_in(0)),
            OpCode::CPUI_CALL if writers.contains(&def) => {
                if !calls.contains(&def) {
                    calls.push(def);
                }
            }
            _ => return None,
        }
    }
    Some(calls)
}

/// Does every path back from `vn` through MULTIEQUAL, COPY and an INDIRECT
/// that does not create its output end at the function's incoming `first`
/// register, `size` bytes wide?
fn reaches_input(data: &Funcdata, vn: VarnodeId, first: &Address, size: int4) -> bool {
    let mut seen = crate::fasthash::FxHashSet::default();
    let mut stack = vec![vn];
    let mut found = false;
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
        let Some(def) = v.get_def() else {
            if !v.is_input() || v.get_addr() != first || v.get_size() != size {
                return false;
            }
            found = true;
            continue;
        };
        let Some(op) = data.obank().get(def) else {
            return false;
        };
        match op.code() {
            OpCode::CPUI_MULTIEQUAL => {
                stack.extend((0..op.num_input()).filter_map(|i| op.get_in(i)))
            }
            OpCode::CPUI_COPY => stack.extend(op.get_in(0)),
            OpCode::CPUI_INDIRECT if !op.is_indirect_creation() => stack.extend(op.get_in(0)),
            _ => return false,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::block_copy;

    #[test]
    fn only_the_block_copies_hand_back_a_result_pointer() {
        assert!(block_copy("memcpy"));
        assert!(block_copy("_memmove"));
        assert!(block_copy("__memcpy_chk"));
        assert!(!block_copy("memset"));
        assert!(!block_copy("strcat"));
        assert!(!block_copy("mempcpy"));
    }
}
