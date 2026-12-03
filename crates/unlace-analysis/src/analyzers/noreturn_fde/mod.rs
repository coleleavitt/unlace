//! (unlace `noreturnfde`) A function whose unwind extent closes every path it
//! can take is no-return.
//!
//! GCC and LLVM emit nothing after a call they know does not return. When such a
//! call ends a function, the function's `.eh_frame` FDE ends right after it, and
//! the next function or its alignment padding follows. `fdeflowbound` (chapter
//! 02) reads that inside the function: flow that falls past the function's own
//! extent is cut there. This pass reads it for the callers. A function is
//! concluded no-return when a walk of its extent from its entry reaches no
//! RETURN and leaves the extent nowhere except through such a sealed call or a
//! call or jump to a known no-return function, and at least one path ends that
//! way.
//!
//! Rust's panic helpers are the shape it exists for. A stripped Rust binary has
//! no names for `core::panicking::panic` or `alloc::raw_vec::handle_error` and
//! calls them through `.got` slots, so neither the Known list nor the Listing's
//! call graph sees them, and every caller kept a fall-through edge after the call
//! into whatever code followed. The structurer built loops and gotos out of those
//! edges.
//!
//! The walk decodes the extent itself, so it needs no Listing and runs in every
//! mode, including `fast`, where the Listing consumers `noreturn_disc` and
//! `noreturn_propagate` do not run. Its conclusions seed those consumers when the
//! Listing is built. Most functions return, and a SLEIGH walk of each would cost
//! more than the rest of a `fast` load, so an extent whose linear sweep with the
//! FLIRT length decoder meets a return is passed over first.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use object::Object;
use unlace_base::space::AddrSpace;
use unlace_sleigh::translate::Translate;

use crate::analyzers::flirt::flirtbranch;
use crate::analyzers::noreturn_propagate::{bytes_at, x86_call_slot};
use crate::listing::classify::{Classified, classify};
use crate::listing::decode::decode_one;
use crate::pass::NoReturnFact;

#[cfg(test)]
mod tests;

/// One instruction as the walk reads it: its flow, and what the x86 bytes add.
#[derive(Clone)]
struct Step {
    flow: Classified,
    /// `ud2`: control never continues.
    trap: bool,
    /// `int3`: a breakpoint, which a debugger may continue past.
    breakpoint: bool,
    /// The `.got` slot an x86 `call [rip+disp32]` reads.
    slot: Option<u64>,
}

/// The functions of `extents` that are no-return by the rule above.
///
/// `extents` are the single-function unwind extents `fdeflowbound` bounds flow
/// with (sorted, disjoint); `withheld` are the cold parts that are no function of
/// their own; `known` holds the entries (and `.got` slots) already known
/// no-return; `resumes` is an entry left out although it never returns, because
/// its caller resumes. Each conclusion joins `known`, and the walks repeat until
/// one round concludes nothing, so a caller that tail-jumps to a function
/// concluded here is concluded too. x86 and x86-64 ELF only: the trap encodings
/// are x86's.
pub fn conclude(
    file: &object::File,
    translate: &dyn Translate,
    code_space: &Rc<AddrSpace>,
    extents: &[(u64, u64)],
    withheld: &[(u64, u64)],
    known: &BTreeSet<u64>,
    resumes: Option<u64>,
) -> Vec<NoReturnFact> {
    let wide = match file.architecture() {
        object::Architecture::X86_64 => true,
        object::Architecture::I386 => false,
        _ => return Vec::new(),
    };
    if file.format() != object::BinaryFormat::Elf {
        return Vec::new();
    }
    let decode = |vma: u64| -> Option<Step> {
        let decoded = decode_one(translate, vma, code_space, false, false).ok()?;
        if decoded.len == 0 {
            return None;
        }
        let head = bytes_at(file, vma, 2.min(decoded.len as usize))?;
        let flow = classify(&decoded.ops, vma, decoded.len);
        let slot = flow
            .flow
            .is_call
            .then(|| x86_call_slot(file, vma, decoded.len, wide))
            .flatten();
        Some(Step {
            flow,
            trap: head == [0x0f, 0x0b],
            breakpoint: head == [0xcc],
            slot,
        })
    };
    let decoded: RefCell<BTreeMap<u64, Option<Step>>> = RefCell::default();
    let step = |vma: u64| -> Option<Step> {
        if let Some(s) = decoded.borrow().get(&vma) {
            return s.clone();
        }
        let s = decode(vma);
        decoded.borrow_mut().insert(vma, s.clone());
        s
    };
    let bitness = if wide { 64 } else { 32 };
    let candidates: Vec<(u64, u64)> = extents
        .iter()
        .filter(|&&(start, _)| {
            !known.contains(&start)
                && Some(start) != resumes
                && !withheld.iter().any(|&(lo, hi)| lo <= start && start < hi)
        })
        .filter(|&&(start, end)| {
            !usize::try_from(end - start)
                .ok()
                .and_then(|len| bytes_at(file, start, len))
                .is_some_and(|code| sweeps_to_return(bitness, code))
        })
        .copied()
        .collect();
    conclude_rounds(&candidates, known, &step)
        .into_iter()
        .map(|addr| NoReturnFact {
            addr,
            name: format!("sub_{addr:x}"),
        })
        .collect()
}

/// The entries of `candidates` the walk concludes no-return, each round's
/// conclusions known to the next, until a round concludes nothing.
fn conclude_rounds(
    candidates: &[(u64, u64)],
    known: &BTreeSet<u64>,
    step: &impl Fn(u64) -> Option<Step>,
) -> BTreeSet<u64> {
    let mut known = known.clone();
    let mut concluded = BTreeSet::new();
    loop {
        let round: Vec<u64> = candidates
            .iter()
            .filter(|&&(start, _)| !concluded.contains(&start))
            .filter(|&&(start, end)| closes_every_path(start, end, &known, step))
            .map(|&(start, _)| start)
            .collect();
        if round.is_empty() {
            return concluded;
        }
        known.extend(&round);
        concluded.extend(round);
    }
}

/// Does a linear sweep of `code` from its first byte meet a return?
///
/// A function whose sweep meets one is taken to return without a walk; only a
/// return no path reaches makes that wrong, and then the function is merely left
/// unconcluded. A sweep that meets an encoding the length decoder does not know
/// answers `false`, so the walk decides.
fn sweeps_to_return(bitness: u32, code: &[u8]) -> bool {
    let mut at = 0;
    while let Some(insn) = code
        .get(at..)
        .and_then(|rest| flirtbranch::decode(bitness, rest))
    {
        if matches!(insn.op, 0xC2 | 0xC3 | 0xCA | 0xCB) {
            return true;
        }
        at += insn.len;
    }
    false
}

/// Does every path from `start` end inside `[start, end)` at a call whose
/// fall-through is `end` or past it, at a call or jump to a `known` target, or at
/// a trap, with at least one path ending at one of the first two and none at a
/// RETURN or a transfer the walk cannot follow?
fn closes_every_path(
    start: u64,
    end: u64,
    known: &BTreeSet<u64>,
    step: &impl Fn(u64) -> Option<Step>,
) -> bool {
    let inside = |vma: u64| start <= vma && vma < end;
    let mut seen = BTreeSet::new();
    let mut todo = vec![start];
    let mut closed = false;
    while let Some(vma) = todo.pop() {
        if !seen.insert(vma) {
            continue;
        }
        let Some(Step {
            flow:
                Classified {
                    flow,
                    flows,
                    fall_through,
                },
            trap,
            breakpoint,
            slot,
        }) = step(vma)
        else {
            return false;
        };
        if trap {
            continue;
        }
        let to_known =
            flows.iter().any(|t| known.contains(t)) || slot.is_some_and(|s| known.contains(&s));
        if breakpoint {
            let next = fall_through.unwrap_or(vma + 1);
            if inside(next) {
                todo.push(next);
            }
            continue;
        }
        if flow.is_call {
            match fall_through {
                _ if to_known => closed = true,
                Some(next) if next >= end => closed = true,
                Some(next) if inside(next) => todo.push(next),
                _ => return false,
            }
            continue;
        }
        if flow.is_terminal || (flow.is_jump && flow.is_computed) {
            return false;
        }
        for &target in flows.iter().filter(|_| flow.is_jump) {
            if inside(target) {
                todo.push(target);
            } else if known.contains(&target) {
                closed = true;
            } else {
                return false;
            }
        }
        if flow.has_fallthrough {
            match fall_through {
                Some(next) if inside(next) => todo.push(next),
                _ => return false,
            }
        }
    }
    closed
}
