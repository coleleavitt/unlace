//! (unlace `literalreach`) A pointer constant that the function reads past the
//! literal it would print as is not that literal.
//!
//! `push_ptr_char_constant_ir` renders a constant pointer to read-only bytes as
//! the NUL-terminated string there. The bytes of a table can read as one: a
//! table of 64-bit primes opens `35 00 00 00 00 00 00 00`, which is `"5"`, and
//! gcc torture's `ht_create` printed `v = "5"; ... *(unsigned long *)&v[0x10]`.
//! The literal holds two bytes; the loop reads the table a word at a time, and
//! the recompiled literal is a different object that the loads run off the end
//! of.
//!
//! The constant, its copies and casts, the pointers it is stepped into by adds
//! of constants, and the pointers a loop carries it through (the offset is then
//! unknown) are followed to every `LOAD` and `STORE` they address. A literal of
//! `limit` bytes (its characters and NUL) is declined when an access at a known
//! offset ends past `limit`, or when an access at an unknown offset is wider than
//! a character: a string is walked a character at a time.

use std::collections::HashSet;

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::VarnodeId;
use crate::funcdata::Funcdata;

/// How many values the walk follows from the constant.
const BUDGET: usize = 256;

/// Does `fd` read or write through the constant `vn` (or a pointer derived from
/// it) past the `limit` bytes of the literal it would print, or wider than a
/// `char_size`-byte character where the offset is not known?
pub fn runs_past_literal(fd: &Funcdata, vn: VarnodeId, limit: u64, char_size: int4) -> bool {
    let mut seen: HashSet<VarnodeId> = HashSet::new();
    let mut work: Vec<(VarnodeId, Option<u64>)> = vec![(vn, Some(0))];
    while let Some((v, off)) = work.pop() {
        if seen.len() > BUDGET {
            return false;
        }
        // The same value at a known offset and at an unknown one are different
        // facts; the unknown one is the one that declines more, so it is visited
        // after the known one was, and a value already seen unknown is done.
        if !seen.insert(v) && off.is_some() {
            continue;
        }
        let Some(node) = fd.vbank().get(v) else {
            continue;
        };
        for user in node.descend_iter().collect::<Vec<_>>() {
            let Some(o) = fd.obank().get(user) else {
                continue;
            };
            let out = o.get_out();
            match o.code() {
                OpCode::CPUI_COPY | OpCode::CPUI_CAST => {
                    if let Some(out) = out {
                        work.push((out, off));
                    }
                }
                OpCode::CPUI_MULTIEQUAL => {
                    if let Some(out) = out {
                        work.push((out, None));
                    }
                }
                OpCode::CPUI_INT_ADD | OpCode::CPUI_PTRADD | OpCode::CPUI_PTRSUB => {
                    let Some(out) = out else { continue };
                    let other = if o.get_in(0) == Some(v) {
                        o.get_in(1)
                    } else if o.code() == OpCode::CPUI_INT_ADD && o.get_in(1) == Some(v) {
                        o.get_in(0)
                    } else {
                        continue;
                    };
                    let step = other
                        .and_then(|x| fd.vbank().get(x))
                        .filter(|x| x.is_constant())
                        .map(|x| x.get_offset());
                    let element = if o.code() == OpCode::CPUI_PTRADD {
                        o.get_in(2)
                            .and_then(|x| fd.vbank().get(x))
                            .map(|x| x.get_offset())
                    } else {
                        Some(1)
                    };
                    let next = match (off, step, element) {
                        (Some(base), Some(step), Some(element)) => {
                            let moved = base.wrapping_add(step.wrapping_mul(element));
                            // A step back past the start is a pointer into another
                            // object; keep it unknown.
                            (moved <= (1 << 31)).then_some(moved)
                        }
                        _ => None,
                    };
                    work.push((out, next));
                }
                OpCode::CPUI_LOAD | OpCode::CPUI_STORE if o.get_in(1) == Some(v) => {
                    let width = if o.code() == OpCode::CPUI_LOAD {
                        out.and_then(|x| fd.vbank().get(x)).map(|x| x.get_size())
                    } else {
                        o.get_in(2).and_then(|x| fd.vbank().get(x)).map(|x| x.get_size())
                    };
                    let Some(width) = width else { continue };
                    let past = match off {
                        Some(off) => off.saturating_add(width as u64) > limit,
                        None => width > char_size,
                    };
                    if past {
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    false
}

