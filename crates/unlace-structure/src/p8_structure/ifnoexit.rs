//! (unlace) The `rule_block_if_no_exit` decision surface: the shared per-block
//! facts the rule's arm tie-break and the deferred scan need, plus the
//! `UNLACE_RS_DEBUG` decision trace that measures them.
//!
//! `CollapseStructure` runs against the `sblocks` `BlockCopy` mirror and has no
//! `Funcdata` back-pointer, so anything that must read the live op list (a
//! block's start address, and whether its trailing `RETURN` is an *artificial*
//! no-return halt rather than a genuine source `return`) is precomputed here by
//! `ActionBlockStructure::apply` and handed over as a side table — the same
//! shape as the existing `complex_blocks` / `switch_blocks` precomputes.

use std::collections::{BTreeMap, BTreeSet};

use unlace_base::types::uint4;

use crate::context::{BlockId, VarnodeId};

/// Per-`bblocks`-block facts the structuring graph cannot read for itself.
#[derive(Debug, Clone, Default)]
pub struct ExitLeafFacts {
    /// `PcodeOp::getHaltType()` of the block's trailing op, when that op is an
    /// artificial halt `RETURN` (`op_mark_halt`).  Absent for a block whose
    /// tail is a genuine `RETURN` or is not a `RETURN` at all.
    pub halt: BTreeMap<BlockId, uint4>,
    /// Start address offset of each block, for the trace only.
    pub addr: BTreeMap<BlockId, u64>,
    /// (unlace `javatry`) The basic blocks a `java_try` dispatch enters.
    pub java_handlers: std::collections::BTreeSet<BlockId>,
    /// (unlace `javatry`) The basic blocks that end in a dispatch.
    pub java_dispatch: std::collections::BTreeSet<BlockId>,
    /// (unlace `noretfirst`) The blocks whose no-return halt follows a call: the
    /// call sits in the block itself, or the halt has a block of its own and
    /// every predecessor ends in a call.  A halt planted where a branch's
    /// fall-through reached the next function (`funcboundflow`) is not here.
    pub noreturn_call: std::collections::BTreeSet<BlockId>,
    /// (unlace `loopcondhoist counted`) The blocks [`is_counted_head`] accepts.
    pub counted_heads: std::collections::BTreeSet<BlockId>,
}

impl ExitLeafFacts {
    /// The halt type of `bb`, 0 when it carries none.
    pub fn halt_type(&self, bb: BlockId) -> uint4 {
        self.halt.get(&bb).copied().unwrap_or(0)
    }

    /// Whether `bb` ends in an artificial halt marked `noreturn` — the
    /// `op_mark_halt` bit a no-return *callee* sets, as distinct from the
    /// `badinstruction` / `unimplemented` / `missing` / `halt` bits, which
    /// produce the identical `return(#0x1:4)` shape from a decode failure.
    pub fn is_noreturn_halt(&self, bb: BlockId) -> bool {
        (self.halt_type(bb) & crate::op::pcodeop_flags::noreturn) != 0
    }

    /// Whether `bb` ends in a no-return halt that a call produced.
    pub fn is_noreturn_call(&self, bb: BlockId) -> bool {
        self.noreturn_call.contains(&bb)
    }
}

/// Render a halt-type bitmask as the flag names, for the trace.
pub fn halt_str(flags: uint4) -> String {
    use crate::op::pcodeop_flags as f;
    if flags == 0 {
        return "-".to_string();
    }
    let mut v: Vec<&str> = Vec::new();
    if (flags & f::noreturn) != 0 {
        v.push("noreturn");
    }
    if (flags & f::halt) != 0 {
        v.push("halt");
    }
    if (flags & f::badinstruction) != 0 {
        v.push("badinstr");
    }
    if (flags & f::unimplemented) != 0 {
        v.push("unimpl");
    }
    if (flags & f::missing) != 0 {
        v.push("missing");
    }
    v.join("|")
}

/// Whether the `UNLACE_RS_DEBUG` decision trace is enabled.
pub fn trace_enabled() -> bool {
    unlace_base::env::var_os("UNLACE_RS_DEBUG").is_some()
}

//===========================================================================
// Option parse (`guardarm on|off`, `loopcondhoist on|off`).
//===========================================================================

/// The `guardarm on|off` ArchOption — source-layout tie-break for the
/// `ruleBlockIfNoExit` clause arm.
pub struct OptionGuardArm;

impl OptionGuardArm {
    /// The option name.
    pub const NAME: &'static str = "guardarm";

    /// Parse `on`/`off`, returning the bool value + a confirmation message.
    pub fn apply(&self, p1: &str) -> unlace_base::error::UnlaceResult<(bool, String)> {
        let val = crate::options::on_or_off(p1)?;
        let prop = if val { "on" } else { "off" };
        Ok((
            val,
            format!("If-no-exit guard-arm layout tie-break turned {prop}"),
        ))
    }
}

/// The `loopcondhoist on|off|counted` ArchOption - defer a loop head in the
/// `ruleBlockIfNoExit` scan so `ruleBlockWhileDo` keeps its head test.
pub struct OptionLoopCondHoist;

impl OptionLoopCondHoist {
    /// The option name.
    pub const NAME: &'static str = "loopcondhoist";

    /// Parse `on`/`off`/`counted`, returning the scope + a confirmation message.
    pub fn apply(&self, p1: &str) -> unlace_base::error::UnlaceResult<(HoistScope, String)> {
        if p1 == "counted" {
            return Ok((
                HoistScope::Counted,
                "If-no-exit loop-head deferral turned on for counted loops".to_string(),
            ));
        }
        let val = crate::options::on_or_off(p1)?;
        let (scope, prop) = if val {
            (HoistScope::All, "on")
        } else {
            (HoistScope::Off, "off")
        };
        Ok((
            scope,
            format!("If-no-exit loop-head deferral turned {prop}"),
        ))
    }
}

/// Which live loop heads the deferred `ruleBlockIfNoExit` scan skips on its
/// first pass (`loopcondhoist`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoistScope {
    /// Upstream component order: no head is deferred.
    Off,
    /// Only heads whose exit test reads an induction variable (see
    /// [`is_counted_head`]).
    Counted,
    /// Every live loop head.
    All,
}

/// Look through value-preserving width changes and copies.
fn strip_copies(data: &crate::funcdata::Funcdata, mut v: VarnodeId) -> VarnodeId {
    use unlace_num::opcodes::OpCode::*;
    for _ in 0..4 {
        let Some(o) = data
            .vbank()
            .get(v)
            .and_then(|n| n.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            break;
        };
        match o.code() {
            CPUI_COPY | CPUI_CAST | CPUI_INT_ZEXT | CPUI_INT_SEXT | CPUI_SUBPIECE => {
                match o.get_in(0) {
                    Some(x) => v = x,
                    None => break,
                }
            }
            _ => break,
        }
    }
    v
}

/// Whether `phi` (a MULTIEQUAL output) is stepped by a constant on some
/// incoming edge: one input is `phi + k`, `phi - k` or `phi + k*size`.
fn is_induction_phi(data: &crate::funcdata::Funcdata, phi: VarnodeId) -> bool {
    use unlace_num::opcodes::OpCode::*;
    let Some(m) = data
        .vbank()
        .get(phi)
        .and_then(|n| n.get_def())
        .and_then(|d| data.obank().get(d))
    else {
        return false;
    };
    (0..m.num_input()).any(|i| {
        let Some(x) = m.get_in(i) else { return false };
        let x = strip_copies(data, x);
        let Some(step) = data
            .vbank()
            .get(x)
            .and_then(|n| n.get_def())
            .and_then(|d| data.obank().get(d))
        else {
            return false;
        };
        if !matches!(step.code(), CPUI_INT_ADD | CPUI_INT_SUB | CPUI_PTRADD) {
            return false;
        }
        let (Some(a), Some(b)) = (step.get_in(0), step.get_in(1)) else {
            return false;
        };
        let konst = |v: VarnodeId| data.vbank().get(v).is_some_and(|n| n.is_constant());
        let is_phi = |v: VarnodeId| holds_value(data, v, phi, 3);
        (is_phi(a) && konst(b)) || (step.code() == CPUI_INT_ADD && konst(a) && is_phi(b))
    })
}

/// The (base, offset) a LOAD or STORE address resolves to: `base + k` for a
/// constant `k`, through copies and casts.
fn address_key(data: &crate::funcdata::Funcdata, addr: VarnodeId) -> (VarnodeId, u64) {
    use unlace_num::opcodes::OpCode::*;
    let addr = strip_copies(data, addr);
    if let Some(o) = data
        .vbank()
        .get(addr)
        .and_then(|n| n.get_def())
        .and_then(|d| data.obank().get(d))
        && matches!(o.code(), CPUI_INT_ADD | CPUI_PTRSUB)
        && let (Some(a), Some(b)) = (o.get_in(0), o.get_in(1))
        && let Some(k) = data.vbank().get(b).filter(|n| n.is_constant())
    {
        return (strip_copies(data, a), k.get_offset());
    }
    (addr, 0)
}

/// The space constant and address key of a LOAD or STORE.
fn access_key(
    data: &crate::funcdata::Funcdata,
    op: &crate::op::PcodeOp,
) -> Option<(u64, (VarnodeId, u64))> {
    let space = data.vbank().get(op.get_in(0)?)?.get_offset();
    Some((space, address_key(data, op.get_in(1)?)))
}

/// The blocks of the loop `head` heads: `head`, and each block it dominates
/// from which a back edge into `head` is reached through blocks it dominates.
/// Empty when no back edge enters `head`.
fn loop_blocks(data: &crate::funcdata::Funcdata, head: BlockId) -> BTreeSet<BlockId> {
    let graph = data.bblocks_ref();
    let dominated_preds = |b: BlockId| {
        let block = graph.block(b);
        (0..block.size_in())
            .map(|i| block.get_in(i))
            .filter(|&p| graph.dominates(head, Some(p)))
            .collect::<Vec<_>>()
    };
    let mut work = dominated_preds(head);
    let mut body = BTreeSet::new();
    if work.is_empty() {
        return body;
    }
    body.insert(head);
    while let Some(b) = work.pop() {
        if body.insert(b) {
            work.extend(dominated_preds(b));
        }
    }
    body
}

/// (unlace `loopcondhoist counted`) Whether `v`, a LOAD in loop head `head`,
/// reads a counter kept in memory: a STORE in the loop `head` heads writes the
/// same address with a LOAD of it stepped by a constant (`i++` on a frame slot
/// the function never promotes to a register, as at -O0 once the body stores
/// through a pointer).
fn is_memory_counter(data: &crate::funcdata::Funcdata, head: BlockId, v: VarnodeId) -> bool {
    use unlace_num::opcodes::OpCode::*;
    let def = |v: VarnodeId| {
        data.vbank()
            .get(v)
            .and_then(|n| n.get_def())
            .and_then(|d| data.obank().get(d))
    };
    let Some(key) = def(v).and_then(|ld| access_key(data, ld)) else {
        return false;
    };
    let konst = |v: VarnodeId| data.vbank().get(v).is_some_and(|n| n.is_constant());
    let reads_key = |v: VarnodeId| {
        def(strip_copies(data, v))
            .is_some_and(|o| o.code() == CPUI_LOAD && access_key(data, o) == Some(key))
    };
    loop_blocks(data, head).into_iter().any(|b| {
        data.bb_ops_iter(b).any(|o| {
            let Some(st) = data.obank().get(o) else {
                return false;
            };
            if st.code() != CPUI_STORE || access_key(data, st) != Some(key) {
                return false;
            }
            let Some(step) = st.get_in(2).map(|x| strip_copies(data, x)).and_then(def) else {
                return false;
            };
            if !matches!(step.code(), CPUI_INT_ADD | CPUI_INT_SUB) {
                return false;
            }
            let (Some(a), Some(b)) = (step.get_in(0), step.get_in(1)) else {
                return false;
            };
            (reads_key(a) && konst(b)) || (step.code() == CPUI_INT_ADD && konst(a) && reads_key(b))
        })
    })
}

/// Whether `v` carries the value of `phi` unchanged: through copies and casts,
/// an INDIRECT over it (a store or call the variable may alias, as an O0 stack
/// slot does), or a MULTIEQUAL whose every input carries it (the latch of a body
/// whose paths only some of which hold such a store).
fn holds_value(data: &crate::funcdata::Funcdata, v: VarnodeId, phi: VarnodeId, depth: u32) -> bool {
    use unlace_num::opcodes::OpCode::*;
    let v = strip_copies(data, v);
    if v == phi {
        return true;
    }
    if depth == 0 {
        return false;
    }
    let Some(o) = data
        .vbank()
        .get(v)
        .and_then(|n| n.get_def())
        .and_then(|d| data.obank().get(d))
    else {
        return false;
    };
    match o.code() {
        CPUI_INDIRECT => o
            .get_in(0)
            .is_some_and(|x| holds_value(data, x, phi, depth - 1)),
        CPUI_MULTIEQUAL => {
            o.num_input() > 0
                && (0..o.num_input()).all(|i| {
                    o.get_in(i)
                        .is_some_and(|x| holds_value(data, x, phi, depth - 1))
                })
        }
        _ => false,
    }
}

/// (unlace `loopcondhoist counted`) Whether basic block `bb` ends in a
/// comparison that reads an induction variable of a loop it heads: an operand
/// of the CBRANCH's comparison is (through copies and casts) a MULTIEQUAL of
/// `bb` stepped by a constant (also when the step reads it through an INDIRECT
/// or a latch MULTIEQUAL), a LOAD in `bb` of a memory slot that a dominated
/// STORE steps by a constant ([`is_memory_counter`]), one arithmetic step over
/// either (`i * i`, `i + k`), a MULTIEQUAL of `bb` over loads compared with a
/// constant (`if (*s) do { ... } while (s[-1]);` rotated to a head test), or a
/// load through an induction variable (`*p`, `p[k]`). Such a
/// head test is the `for` condition of a counted loop or pointer walk, so it
/// is the test `ruleBlockWhileDo` must keep.
pub fn is_counted_head(data: &crate::funcdata::Funcdata, bb: BlockId) -> bool {
    use unlace_num::opcodes::OpCode::*;
    let Some(br) = data.bb_op_tail(bb).and_then(|t| data.obank().get(t)) else {
        return false;
    };
    if br.code() != CPUI_CBRANCH {
        return false;
    }
    let Some(mut cond) = br.get_in(1) else {
        return false;
    };
    let def = |v: VarnodeId| {
        data.vbank()
            .get(v)
            .and_then(|n| n.get_def())
            .and_then(|d| data.obank().get(d))
    };
    for _ in 0..4 {
        match def(cond) {
            Some(o) if o.code() == CPUI_BOOL_NEGATE => match o.get_in(0) {
                Some(x) => cond = x,
                None => return false,
            },
            _ => break,
        }
    }
    let Some(cmp) = def(cond) else {
        return false;
    };
    if !matches!(
        cmp.code(),
        CPUI_INT_EQUAL
            | CPUI_INT_NOTEQUAL
            | CPUI_INT_LESS
            | CPUI_INT_LESSEQUAL
            | CPUI_INT_SLESS
            | CPUI_INT_SLESSEQUAL
    ) {
        return false;
    }
    let head_iv = |v: VarnodeId| {
        let v = strip_copies(data, v);
        def(v).is_some_and(|o| {
            (o.code() == CPUI_MULTIEQUAL && o.get_parent() == Some(bb) && is_induction_phi(data, v))
                || (o.code() == CPUI_LOAD
                    && o.get_parent() == Some(bb)
                    && is_memory_counter(data, bb, v))
        })
    };
    let konst = |v: VarnodeId| data.vbank().get(v).is_some_and(|n| n.is_constant());
    // `i * i`, `i * k`, `i + k`, `i << k`: one arithmetic step over the
    // induction variable, each operand the variable or a constant.
    let iv_expr = |v: VarnodeId| {
        let Some(o) = def(strip_copies(data, v)) else {
            return false;
        };
        if !matches!(
            o.code(),
            CPUI_INT_MULT | CPUI_INT_ADD | CPUI_INT_SUB | CPUI_INT_LEFT
        ) {
            return false;
        }
        let (Some(a), Some(b)) = (o.get_in(0), o.get_in(1)) else {
            return false;
        };
        (head_iv(a) || head_iv(b)) && (head_iv(a) || konst(a)) && (head_iv(b) || konst(b))
    };
    // A loop-carried loaded value tested directly against a constant: the
    // MULTIEQUAL of `bb` merges the load before the loop with the load at its
    // bottom (`if (*s) do { ... } while (s[-1]);`, rotated to a head test).
    let loaded_phi = |v: VarnodeId| {
        let v = strip_copies(data, v);
        def(v).is_some_and(|o| {
            o.code() == CPUI_MULTIEQUAL
                && o.get_parent() == Some(bb)
                && (0..o.num_input()).all(|i| {
                    o.get_in(i)
                        .and_then(|x| def(strip_copies(data, x)))
                        .is_some_and(|l| l.code() == CPUI_LOAD)
                })
        })
    };
    let against_const = (0..cmp.num_input()).any(|i| cmp.get_in(i).is_some_and(konst));
    (0..cmp.num_input()).any(|i| {
        let Some(v) = cmp.get_in(i) else { return false };
        if head_iv(v) || iv_expr(v) || (against_const && loaded_phi(v)) {
            return true;
        }
        // `*iv` or `iv[k]`: a pointer walk tests the element it points at.
        let Some(ld) = def(strip_copies(data, v)) else {
            return false;
        };
        if ld.code() != CPUI_LOAD {
            return false;
        }
        let Some(mut addr) = ld.get_in(1) else {
            return false;
        };
        addr = strip_copies(data, addr);
        if let Some(o) = def(addr)
            && matches!(o.code(), CPUI_PTRADD | CPUI_PTRSUB | CPUI_INT_ADD)
            && let (Some(a), Some(b)) = (o.get_in(0), o.get_in(1))
            && konst(b)
        {
            addr = a;
        }
        head_iv(addr)
    })
}

/// Monotone counter of `ActionBlockStructure::apply` invocations, so a trace
/// line can be attributed to a particular `collapse_all` run (the action pool
/// re-runs the structuring action, and `take_pending_flips` re-orients the CFG
/// between runs, so the run index is load-bearing).
pub fn next_apply_index() -> u32 {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// (unlace) Source-layout tie-break for `CollapseStructure::ruleBlockIfNoExit`'s
/// clause arm (option `guardarm`, default-off opt-in).  Only fires when BOTH
/// arms are eligible clauses; the earlier-addressed arm becomes the `if`
/// clause instead of out-index 0.
#[derive(Clone, Debug, PartialEq)]
pub struct GuardArm(pub bool);

impl crate::optionset::UnlaceOption for GuardArm {
    const NAME: &'static str = "guardarm";
    crate::unlace_option_id!();

    fn unset() -> Self {
        GuardArm(false)
    }

    fn shipped() -> Self {
        GuardArm(false)
    }

    fn parse(value: &str) -> unlace_base::error::UnlaceResult<(Self, String)> {
        let (v, msg) = crate::ifnoexit::OptionGuardArm.apply(value)?;
        Ok((GuardArm(v), msg))
    }
}

/// (unlace) Defer a live loop head in `CollapseStructure`'s deferred
/// `ruleBlockIfNoExit` scan while a non-head candidate remains (option
/// `loopcondhoist`; `counted` by default, which defers only counted-loop
/// heads), so `ruleBlockWhileDo` keeps the loop's head test instead of
/// emitting `while(true) { if (!C) ...; }`.
#[derive(Clone, Debug, PartialEq)]
pub struct LoopCondHoist(pub HoistScope);

impl crate::optionset::UnlaceOption for LoopCondHoist {
    const NAME: &'static str = "loopcondhoist";
    crate::unlace_option_id!();

    fn unset() -> Self {
        LoopCondHoist(HoistScope::Off)
    }

    fn shipped() -> Self {
        LoopCondHoist(HoistScope::Counted)
    }

    fn parse(value: &str) -> unlace_base::error::UnlaceResult<(Self, String)> {
        let (v, msg) = crate::ifnoexit::OptionLoopCondHoist.apply(value)?;
        Ok((LoopCondHoist(v), msg))
    }
}

#[cfg(test)]
mod tests;
