//! (unlace) A value a loop carries and returns keeps its in-loop uses (option `loopreturn`, P4).
//!
//! `Funcdata::onlyOpUse` (funcdata_varnode.cc:1851) refuses a RETURN trial whose value reaches a
//! branch, a load or a store: a register the function branches on or addresses memory with is
//! taken for something it inspects, not something it returns. A loop that keeps its result in
//! the return register and also tests it, indexes with it or stores what it computes falls to
//! that test on every use: a running maximum (`if (a[i] > m) m = a[i];`), a find-first loop, a
//! remainder carried through a long division, the previous node of a list reversal. With a
//! caller in the same decompile the callers' read forces the return
//! (`voidret`); with none the function printed `void` and a caller linked against it read
//! garbage (unlace#1814).
//!
//! With the option on, a RETURN trial's value is proved a loop result when
//!
//! 1. every path into the RETURN sets it (`voidret::defined_width`): a compiler that returns
//!    a value sets the register on every path, where a scratch register a void function used
//!    in a loop is usually unset on the path that skips the loop;
//! 2. the merges that carry it to the RETURN (through MULTIEQUAL, COPY, ZEXT, SUBPIECE and
//!    PIECE) include one whose input arrives over a loop back edge; and
//! 3. some back-edge value is not a step: it is not `x +/- constant` of a value in that web,
//!    nor a merge of such steps. A counter that a void loop leaves in the register keeps
//!    upstream's verdict; a value the loop loads, selects between, divides or copies from
//!    another register does not.
//!
//! The walk then does not count a branch, load or store of the value as a competing use when the
//! op lies in the body of such a loop: a store of the total after the loop still marks the
//! register a scratch one. A call that reads the value still does.

use std::collections::BTreeSet;

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;

crate::unlace_flag!(
    /// (unlace `loopreturn`) A loop result's branch, load and store uses are not competing uses.
    LoopReturn,
    "loopreturn",
    "loop-carried return value",
    unset: false,
    shipped: true
);

/// How far below a back-edge value a step is looked for.
const STEP_DEPTH: usize = 6;

/// The Varnodes that reach `start` through the ops a returned register is built from, and the
/// ones such ops make of them, each defined by one of those ops (a load or an add the web is fed
/// from is not in it).
fn web(data: &Funcdata, start: VarnodeId) -> Option<BTreeSet<VarnodeId>> {
    let mut seen = BTreeSet::new();
    let mut work = vec![start];
    let mut visited = BTreeSet::new();
    while let Some(vn) = work.pop() {
        if !visited.insert(vn) {
            continue;
        }
        if visited.len() > 512 {
            return None;
        }
        let Some(def) = data
            .vbank()
            .get(vn)
            .and_then(|v| v.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            continue;
        };
        match def.code() {
            OpCode::CPUI_MULTIEQUAL | OpCode::CPUI_PIECE => {
                seen.insert(vn);
                work.extend((0..def.num_input()).filter_map(|k| def.get_in(k)));
            }
            OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT | OpCode::CPUI_SUBPIECE => {
                seen.insert(vn);
                work.extend(def.get_in(0));
            }
            _ => {}
        }
    }
    // The merges and copies that take a web value on: a value computed in the loop body and
    // returned from there reaches the head of the loop as the input over the back edge.
    let mut work: Vec<VarnodeId> = seen.iter().copied().chain([start]).collect();
    while let Some(vn) = work.pop() {
        let Some(v) = data.vbank().get(vn) else {
            continue;
        };
        for op in v.descend_iter() {
            let Some(o) = data.obank().get(op) else {
                continue;
            };
            if !matches!(
                o.code(),
                OpCode::CPUI_MULTIEQUAL
                    | OpCode::CPUI_COPY
                    | OpCode::CPUI_INT_ZEXT
                    | OpCode::CPUI_SUBPIECE
                    | OpCode::CPUI_PIECE
            ) {
                continue;
            }
            if let Some(out) = o.get_out()
                && seen.insert(out)
            {
                if seen.len() > 512 {
                    return None;
                }
                work.push(out);
            }
        }
    }
    Some(seen)
}

/// Whether `vn` is a MULTIEQUAL with an input over a loop back edge: the head of a carried value.
fn is_loop_phi(data: &Funcdata, vn: VarnodeId) -> bool {
    let Some(def) = data.vbank().get(vn).and_then(|v| v.get_def()) else {
        return false;
    };
    data.obank().get(def).is_some_and(|o| {
        o.code() == OpCode::CPUI_MULTIEQUAL
            && (0..o.num_input() as int4).any(|k| back_edge(data, def, k).is_some())
    })
}

/// Whether `vn`, a value a loop carries around its back edge, adds nothing the loop did not
/// have: a constant, `x +/- constant`, the carried value itself (the head of a loop, or a copy
/// of one) or a merge or piece of those. A value it loads, divides or takes from another
/// register is data.
fn is_step(data: &Funcdata, vn: VarnodeId, depth: usize) -> bool {
    if depth > STEP_DEPTH {
        return false;
    }
    let Some(v) = data.vbank().get(vn) else {
        return false;
    };
    if v.is_constant() {
        return true;
    }
    if is_loop_phi(data, vn) {
        return true;
    }
    let Some(def) = v.get_def().and_then(|d| data.obank().get(d)) else {
        return false;
    };
    let step = |k: int4| {
        def.get_in(k)
            .is_some_and(|i| is_step(data, i, depth + 1))
    };
    match def.code() {
        OpCode::CPUI_INT_ADD | OpCode::CPUI_INT_SUB => (0..2).any(|k| {
            def.get_in(k)
                .and_then(|i| data.vbank().get(i))
                .is_some_and(|i| i.is_constant())
        }),
        OpCode::CPUI_COPY | OpCode::CPUI_INT_ZEXT | OpCode::CPUI_SUBPIECE => step(0),
        OpCode::CPUI_PIECE => step(0) && step(1),
        OpCode::CPUI_MULTIEQUAL => (0..def.num_input() as int4).all(step),
        _ => false,
    }
}

/// The source block of input `k` of the MULTIEQUAL `phi` when it arrives over a loop back edge:
/// an in-edge whose source block the MULTIEQUAL's block dominates; with the loop's head.
fn back_edge(data: &Funcdata, phi: OpId, k: int4) -> Option<(BlockId, BlockId)> {
    let head = data.obank().get(phi)?.get_parent()?;
    let block = data.bblocks_ref().block(head);
    if k >= block.size_in() {
        return None;
    }
    let latch = block.get_in(k);
    data.bblocks_ref()
        .dominates(head, Some(latch))
        .then_some((head, latch))
}

/// The blocks of the natural loop of the back edge `latch` to `head`.
fn loop_body(data: &Funcdata, head: BlockId, latch: BlockId, into: &mut Vec<BlockId>) {
    let mut body = BTreeSet::from([head]);
    let mut work = vec![latch];
    while let Some(b) = work.pop() {
        if !body.insert(b) || body.len() > 4096 {
            continue;
        }
        let block = data.bblocks_ref().block(b);
        work.extend((0..block.size_in()).map(|i| block.get_in(i)));
    }
    for b in body {
        if !into.contains(&b) {
            into.push(b);
        }
    }
}

/// The blocks of the loops that carry the value `slot` of the RETURN `ret` to it as a result
/// (empty when it is not proved one).
#[doc(hidden)]
pub fn loop_blocks(data: &Funcdata, ret: OpId, slot: int4) -> Vec<BlockId> {
    let mut blocks = Vec::new();
    if !data.get_arch().unlace_options.get::<LoopReturn>().0 {
        return blocks;
    }
    let Some(o) = data.obank().get(ret) else {
        return blocks;
    };
    if o.code() != OpCode::CPUI_RETURN {
        return blocks;
    }
    let Some(value) = o.get_in(slot) else {
        return blocks;
    };
    let width = crate::voidret::defined_width(data, value, &mut BTreeSet::new());
    if width <= 0 {
        if std::env::var_os("UNLACE_RETREC_TRACE").is_some() {
            eprintln!("loopreturn {} slot {} is not set on every path", data.get_name(), slot);
        }
        return blocks;
    }
    let Some(web) = web(data, value) else {
        return blocks;
    };
    for &vn in &web {
        let Some(def) = data.vbank().get(vn).and_then(|v| v.get_def()) else {
            continue;
        };
        let Some(phi) = data
            .obank()
            .get(def)
            .filter(|p| p.code() == OpCode::CPUI_MULTIEQUAL)
        else {
            continue;
        };
        for k in 0..phi.num_input() as int4 {
            let Some((head, latch)) = back_edge(data, def, k) else {
                continue;
            };
            if phi
                .get_in(k)
                .is_some_and(|carried| !is_step(data, carried, 0))
            {
                loop_body(data, head, latch, &mut blocks);
            }
        }
    }
    if std::env::var_os("UNLACE_RETREC_TRACE").is_some() {
        eprintln!(
            "loopreturn {} slot {} web {} blocks {}",
            data.get_name(),
            slot,
            web.len(),
            blocks.len()
        );
    }
    blocks
}

/// Fill this pass's hooks ([`crate::passhooks`]).
pub fn provide(hooks: &mut crate::passhooks::UnlaceHookSlots) {
    hooks.loopreturn_loop_blocks = Some(loop_blocks);
}
