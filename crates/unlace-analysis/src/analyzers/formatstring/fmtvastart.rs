//! (unlace `formatcallees`) Where a format function's named parameters end,
//! read from its own `va_start`.
//!
//! The site override `fmtcallee` builds puts the format's conversions right
//! after the format, so the format must be the callee's last named parameter.
//! It is not always: glibc's clang fortify path replaces `printf` with the
//! static wrapper `_ZL6printfPKcU17pass_object_size1z`, `printf(const char
//! *fmt pass_object_size(1), ...)`, whose hidden object-size parameter takes
//! the register after the format (`rsi`), and the caller's variadic arguments
//! start one register later. Typed with the conversions right after the
//! format, every site of that wrapper printed its arguments one slot early and
//! dropped the last one; `decompile-all` then found a callee's result read by
//! no caller and made the callee `void` (#1842).
//!
//! On x86-64 System V the callee itself says where the named parameters end.
//! `va_start` stores the `va_list`'s `gp_offset`, eight times the number of
//! named general-register parameters, and `fp_offset`, 48 plus sixteen times
//! the number of named vector-register parameters (System V AMD64 ABI, 3.5.7).
//! clang stores the pair as one eight-byte constant (`movabs
//! $0x3000000010,%rax; mov %rax,(%rsp)`: two named general registers, no
//! vector one); gcc stores the two four-byte words beside each other. Any
//! function of the image this analyzer admits as a format function reached
//! a `va_list` library function or tests `al` at its entry, so it ran
//! `va_start`. [`named_general_slots`] finds the pair in the function's body
//! and returns the named general-register count; the sites then get an
//! untyped word for every general slot between the format and that count.
//!
//! A hidden slot the callee never reads is no argument of the call. The
//! fortify wrapper overwrites `rsi` with the format before it reads it
//! (`mov %rdi,%rsi`), so the object size the caller would pass is dead there,
//! and clang passes nothing: the callers leave `rsi` as they found it. Such a
//! slot is left out of the site's parameter list, with its storage still
//! reserved so the conversions land after it ([`written_before_read`]);
//! declaring it made the caller's own incoming `rsi` an argument, and `main`
//! a function of two parameters. A slot the callee reads first, or neither
//! reads nor writes on its straight-line entry, stays an untyped word.

use unlace_base::space::spacetype;
use unlace_num::opcodes::OpCode;
use unlace_num::pcoderaw::VarnodeData;

use crate::listing::Listing;

use super::fmtcallee::Inputs;
use super::fmtstatic::{self, Key, LiftCache};

/// How many instructions of a format function's body the `va_start` search
/// reads.
const BODY_INSNS: usize = 512;

/// How many instructions of a format function's entry the read-before-write
/// walk looks at, as `fmtcallee`'s `AL` test does.
const ENTRY_INSNS: usize = 24;

/// The general-register save area holds six registers; the vector area that
/// follows it holds eight sixteen-byte registers.
const GP_AREA: u64 = 6 * 8;
const FP_AREA_END: u64 = GP_AREA + 8 * 16;

/// The number of named general-register parameters of the x86-64 System V
/// variadic function at `entry`, read from the `gp_offset` its `va_start`
/// stores, when its body stores one `gp_offset`/`fp_offset` pair.
pub(super) fn named_general_slots(inp: &Inputs, entry: u64, lifts: &mut LiftCache) -> Option<u64> {
    let end = inp.listing.next_function_after(entry).map(|f| f.entry);
    let mut found: Option<u64> = None;
    let mut words: Vec<((Key, u64), u64)> = Vec::new();
    let mut seen = 0usize;
    for (&vma, _) in inp.listing.instructions_in_range(entry, end) {
        seen += 1;
        if seen > BODY_INSNS {
            break;
        }
        let Some(lifted) = fmtstatic::lift(inp.ctx, vma, lifts) else {
            continue;
        };
        if !lifted.ok {
            continue;
        }
        for (opc, _, ins) in &lifted.ops {
            if *opc != OpCode::CPUI_STORE || ins.len() != 3 {
                continue;
            }
            let Some(value) = stored_constant(inp, inp.listing, vma, &lifted.ops, &ins[2], lifts)
            else {
                continue;
            };
            match ins[2].size {
                8 => {
                    if let Some(gp) = pair(value & 0xffff_ffff, value >> 32) {
                        if found.is_some_and(|f| f != gp) {
                            return None;
                        }
                        found = Some(gp);
                    }
                }
                4 => {
                    if let Some(at) = pointer_base(&lifted.ops, &ins[1]) {
                        words.push((at, value));
                    }
                }
                _ => {}
            }
        }
    }
    for ((base, off), gp) in &words {
        for ((base2, off2), fp) in &words {
            if base2 == base
                && *off2 == off.wrapping_add(4)
                && let Some(n) = pair(*gp, *fp)
            {
                if found.is_some_and(|f| f != n) {
                    return None;
                }
                found = Some(n);
            }
        }
    }
    found
}

/// Does the function at `entry` write all of `key` before it reads any of it,
/// within its first straight-line instructions? The incoming value is dead
/// there.
pub(super) fn written_before_read(
    inp: &Inputs,
    entry: u64,
    key: &Key,
    lifts: &mut LiftCache,
) -> bool {
    let (space, off, size) = *key;
    let hi = off + u64::from(size);
    let overlaps = |k: Key| k.0 == space && k.1 < hi && off < k.1 + u64::from(k.2);
    let covers = |k: Key| k.0 == space && k.1 <= off && hi <= k.1 + u64::from(k.2);
    let mut at = entry;
    for _ in 0..ENTRY_INSNS {
        let Some(lifted) = fmtstatic::lift(inp.ctx, at, lifts) else {
            return false;
        };
        if !lifted.ok {
            return false;
        }
        for (_, out, ins) in &lifted.ops {
            if ins.iter().filter_map(fmtstatic::key_of).any(overlaps) {
                return false;
            }
            if let Some(k) = out.as_ref().and_then(fmtstatic::key_of)
                && overlaps(k)
            {
                return covers(k);
            }
        }
        let Some(insn) = inp.listing.instruction_at(at) else {
            return false;
        };
        if insn.flow.is_call || insn.flow.is_jump {
            return false;
        }
        match insn.fall_through {
            Some(next) => at = next,
            None => return false,
        }
    }
    false
}

/// The named general-register count a `gp_offset`/`fp_offset` pair states, or
/// `None` when the two are not a `va_start`'s.
fn pair(gp: u64, fp: u64) -> Option<u64> {
    (gp % 8 == 0 && gp <= GP_AREA && fp >= GP_AREA && fp <= FP_AREA_END && (fp - GP_AREA) % 16 == 0)
        .then_some(gp / 8)
}

/// What a varnode of one instruction holds, followed through the COPYs and
/// `INT_ADD`s of constants that the instruction's own earlier ops define.
enum Source {
    Constant(u64),
    /// A register, plus a constant the instruction added to it.
    Register(Key, u64),
}

fn source(
    ops: &[(OpCode, Option<VarnodeData>, Vec<VarnodeData>)],
    vn: &VarnodeData,
) -> Option<Source> {
    let mut cur = vn.clone();
    let mut added = 0u64;
    for _ in 0..8 {
        let space = cur.space.as_ref()?;
        match space.get_type() {
            spacetype::IPTR_CONSTANT => {
                return Some(Source::Constant(cur.offset.wrapping_add(added)));
            }
            spacetype::IPTR_PROCESSOR => {
                return Some(Source::Register(fmtstatic::key_of(&cur)?, added));
            }
            _ => {}
        }
        let (opc, _, ins) = ops.iter().find(|(_, out, _)| {
            out.as_ref().is_some_and(|o| {
                o.space.as_ref().map(|s| s.get_index()) == Some(space.get_index())
                    && o.offset == cur.offset
                    && o.size == cur.size
            })
        })?;
        match (opc, ins.as_slice()) {
            (OpCode::CPUI_COPY, [from]) => cur = from.clone(),
            (OpCode::CPUI_INT_ADD, [a, b]) => {
                let constant = |v: &VarnodeData| {
                    v.space
                        .as_ref()
                        .is_some_and(|s| s.get_type() == spacetype::IPTR_CONSTANT)
                };
                if constant(b) {
                    added = added.wrapping_add(b.offset);
                    cur = a.clone();
                } else if constant(a) {
                    added = added.wrapping_add(a.offset);
                    cur = b.clone();
                } else {
                    return None;
                }
            }
            _ => return None,
        }
    }
    None
}

/// The constant a STORE writes: the value itself, or the register's value as
/// the store's own block last set it.
fn stored_constant(
    inp: &Inputs,
    listing: &Listing,
    vma: u64,
    ops: &[(OpCode, Option<VarnodeData>, Vec<VarnodeData>)],
    value: &VarnodeData,
    lifts: &mut LiftCache,
) -> Option<u64> {
    match source(ops, value)? {
        Source::Constant(v) => Some(v),
        Source::Register(key, 0) => {
            fmtstatic::resolve_at(inp.ctx, listing, vma, &key, inp.gettext, lifts, false)
        }
        Source::Register(..) => None,
    }
}

/// The register and constant offset a STORE's pointer is formed from within its
/// own instruction.
fn pointer_base(
    ops: &[(OpCode, Option<VarnodeData>, Vec<VarnodeData>)],
    pointer: &VarnodeData,
) -> Option<(Key, u64)> {
    match source(ops, pointer)? {
        Source::Register(key, off) => Some((key, off)),
        Source::Constant(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::pair;

    #[test]
    fn a_va_start_pair_names_the_general_count() {
        // clang's fortify printf wrapper: fmt and the hidden size, no doubles.
        assert_eq!(pair(0x10, 0x30), Some(2));
        // printf(fmt, ...): one named general register.
        assert_eq!(pair(8, 48), Some(1));
        // log(int, double, const char *, ...): two general, one vector.
        assert_eq!(pair(16, 64), Some(2));
        assert_eq!(pair(48, 176), Some(6));
    }

    #[test]
    fn other_constants_are_no_va_start() {
        assert_eq!(pair(4, 48), None);
        assert_eq!(pair(56, 48), None);
        assert_eq!(pair(8, 40), None);
        assert_eq!(pair(8, 56), None);
        assert_eq!(pair(8, 192), None);
    }
}
