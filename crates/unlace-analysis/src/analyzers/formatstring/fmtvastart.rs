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
//! vector one); gcc stores the two four-byte words beside each other. A
//! function of the image this analyzer admits as a format function reached
//! a `va_list` library function or tests `al` at its entry; that is taken to
//! mean it runs `va_start`, but it proves nothing, and when the search finds
//! no pair the format is taken as the last named parameter.
//! [`named_general_slots`] finds the pair in the function's body and returns
//! the named general-register count; the sites then get an untyped word for
//! every general slot between the format and that count. Only the general
//! registers are placed this way: a named vector or stack parameter after the
//! format is not seen. A `gp_offset` of 48 says all six general registers are
//! named and no more, so named stack parameters may follow; such a callee's
//! sites are not typed (`fmtcallee`).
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

/// How many instructions apart gcc's `gp_offset` and `fp_offset` stores may be.
const PAIR_INSNS: usize = 8;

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
///
/// gcc's two four-byte words count as a pair only as one `va_list`'s: stored
/// at adjacent offsets off the same base register, at most [`PAIR_INSNS`]
/// instructions apart, with no transfer of control (a call, a jump, a return)
/// between them, and nothing between them writing the base register or storing
/// over either word. A struct or array that happens to hold two such constants
/// elsewhere is no `va_start`.
pub(super) fn named_general_slots(inp: &Inputs, entry: u64, lifts: &mut LiftCache) -> Option<u64> {
    let end = inp.listing.next_function_after(entry).map(|f| f.entry);
    let mut found: Option<u64> = None;
    let mut words: Vec<(Key, u64, u64, usize)> = Vec::new();
    let mut writes: Vec<(Key, usize)> = Vec::new();
    let mut stores: Vec<(Key, u64, u64, usize)> = Vec::new();
    let mut flows: Vec<usize> = Vec::new();
    let mut seen = 0usize;
    for (&vma, insn) in inp.listing.instructions_in_range(entry, end) {
        seen += 1;
        if seen > BODY_INSNS {
            break;
        }
        if insn.flow.is_call || insn.flow.is_jump || insn.fall_through.is_none() {
            flows.push(seen);
        }
        let Some(lifted) = fmtstatic::lift(inp.ctx, vma, lifts) else {
            continue;
        };
        if !lifted.ok {
            continue;
        }
        for (opc, out, ins) in &lifted.ops {
            if let Some(k) = out.as_ref().and_then(fmtstatic::key_of) {
                writes.push((k, seen));
            }
            if *opc != OpCode::CPUI_STORE || ins.len() != 3 {
                continue;
            }
            if let Some((base, off)) = pointer_base(&lifted.ops, &ins[1]) {
                stores.push((base, off, u64::from(ins[2].size), seen));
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
                    if let Some((base, off)) = pointer_base(&lifted.ops, &ins[1]) {
                        words.push((base, off, value, seen));
                    }
                }
                _ => {}
            }
        }
    }
    let together = |base: Key, off: u64, a: usize, b: usize| {
        let (lo, hi) = (a.min(b), a.max(b));
        hi - lo <= PAIR_INSNS
            && !flows.iter().any(|&f| lo <= f && f < hi)
            && !writes
                .iter()
                .any(|&(k, w)| lo < w && w < hi && overlap(k, base) != 0)
            && !stores.iter().any(|&(k, o, size, w)| {
                lo < w
                    && w < hi
                    && k == base
                    && o < off.wrapping_add(8)
                    && off < o.wrapping_add(size)
            })
    };
    for &(base, off, gp, at) in &words {
        for &(base2, off2, fp, at2) in &words {
            if base2 == base
                && off2 == off.wrapping_add(4)
                && together(base, off, at, at2)
                && let Some(n) = pair(gp, fp)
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
///
/// The bytes are tracked one by one: x86-64's `mov %edi,%esi` writes `esi` and
/// then zero-extends it into `rsi`, reading only the bytes it just wrote. A
/// same-register `xor` or `sub` reads nothing (it is zero whatever the register
/// held), and a write after a branch inside the instruction's own p-code (a
/// `cmov`) may not happen, so it kills nothing.
pub(super) fn written_before_read(
    inp: &Inputs,
    entry: u64,
    key: &Key,
    lifts: &mut LiftCache,
) -> bool {
    if key.2 == 0 || key.2 > 64 {
        return false;
    }
    let full = u64::MAX >> (64 - key.2);
    let mut written = 0u64;
    let mut at = entry;
    for _ in 0..ENTRY_INSNS {
        let Some(lifted) = fmtstatic::lift(inp.ctx, at, lifts) else {
            return false;
        };
        if !lifted.ok {
            return false;
        }
        let mut branched = false;
        for (opc, out, ins) in &lifted.ops {
            let zeroing = matches!(opc, OpCode::CPUI_INT_XOR | OpCode::CPUI_INT_SUB)
                && ins.len() == 2
                && fmtstatic::key_of(&ins[0]).is_some()
                && fmtstatic::key_of(&ins[0]) == fmtstatic::key_of(&ins[1]);
            if !zeroing
                && ins
                    .iter()
                    .filter_map(fmtstatic::key_of)
                    .any(|k| overlap(k, *key) & !written != 0)
            {
                return false;
            }
            if matches!(
                opc,
                OpCode::CPUI_BRANCH | OpCode::CPUI_CBRANCH | OpCode::CPUI_BRANCHIND
            ) {
                branched = true;
            }
            if !branched && let Some(k) = out.as_ref().and_then(fmtstatic::key_of) {
                written |= overlap(k, *key);
                if written == full {
                    return true;
                }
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

/// The bytes of `key` (at most 64) that `k` covers, as a mask with bit `i` for
/// `key`'s byte `i`.
fn overlap(k: Key, key: Key) -> u64 {
    if k.0 != key.0 || key.2 == 0 || key.2 > 64 {
        return 0;
    }
    let lo = k.1.max(key.1);
    let hi = (k.1 + u64::from(k.2)).min(key.1 + u64::from(key.2));
    if lo >= hi {
        return 0;
    }
    let width = (hi - lo) as u32;
    let mask = if width >= 64 {
        u64::MAX
    } else {
        (1u64 << width) - 1
    };
    mask << (lo - key.1)
}

/// The named general-register count a `gp_offset`/`fp_offset` pair states, or
/// `None` when the two are not a `va_start`'s. A format function names its
/// format, so its `gp_offset` is at least 8.
fn pair(gp: u64, fp: u64) -> Option<u64> {
    (gp % 8 == 0
        && gp > 0
        && gp <= GP_AREA
        && fp >= GP_AREA
        && fp <= FP_AREA_END
        && (fp - GP_AREA) % 16 == 0)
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
    use super::{overlap, pair};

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
        assert_eq!(pair(0, 48), None);
    }

    #[test]
    fn overlap_marks_the_bytes_of_the_key_a_varnode_covers() {
        let rsi = (2, 0x30, 8);
        assert_eq!(overlap((2, 0x30, 4), rsi), 0x0f);
        assert_eq!(overlap((2, 0x30, 8), rsi), 0xff);
        assert_eq!(overlap((2, 0x34, 4), rsi), 0xf0);
        assert_eq!(overlap((2, 0x38, 8), rsi), 0);
        assert_eq!(overlap((3, 0x30, 8), rsi), 0);
    }
}
