//! (unlace `godeferexit`) Where a Go function's deferred calls run: at each exit, most
//! recently registered first.
//!
//! Go runs the defers a frame has registered when it returns, last registered first
//! (`runtime.deferreturn` drains them). With `option godeferexit` on, each `RETURN` of a
//! function on a Go image prints one statement line per deferred call that the frame
//! registered before it: a `runtime.deferproc` with a constant funcval whose block
//! dominates the return, or which sits earlier in the return's own block. The raw
//! registration still prints. Opaque funcvals are not named.
//!
//! `DeferEvent` and `deferred_calls_at_exits` hold the ordering. `exit_call_lines` is the
//! part the printer calls.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use unlace_base::address::Address;
use unlace_num::opcodes::OpCode;

use crate::architecture::Architecture;
use crate::context::{BlockId, OpId};
use crate::funcdata::Funcdata;

crate::unlace_flag!(
    /// (unlace `godeferexit`) Print a Go function's deferred calls before each return.
    GoDeferExit,
    "godeferexit",
    "Go deferred calls at exits",
    unset: false,
    shipped: false
);

/// One event on a path through a function, in program order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeferEvent<'a> {
    /// A `runtime.deferproc` registration of the named deferred call.
    Register(&'a str),
    /// A function exit (a `return`, or the end of the body).
    Exit,
}

/// The deferred calls that run at each `Exit` in `events`, in the order they run.
///
/// The result has one inner list per `Exit`, in the same order as the exits. Each inner
/// list holds the names registered before that exit and not yet run, most recent first.
/// Nothing runs at an exit with no earlier registration, which yields an empty list.
pub fn deferred_calls_at_exits<'a>(events: &[DeferEvent<'a>]) -> Vec<Vec<&'a str>> {
    let mut pending: Vec<&'a str> = Vec::new();
    let mut at_exits = Vec::new();
    for event in events {
        match *event {
            DeferEvent::Register(name) => pending.push(name),
            DeferEvent::Exit => at_exits.push(pending.iter().rev().copied().collect()),
        }
    }
    at_exits
}

/// Temporary diagnostic for the run lane: prints to stderr when UNLACE_GODEFER_TRACE is set.
fn trace(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("UNLACE_GODEFER_TRACE").is_some() {
        eprintln!("godefer-trace: {args}");
    }
}

/// A `runtime.deferproc` of a constant funcval: the op's address (the program order
/// proxy), its block and the funcval's name.
struct Registration {
    addr: u64,
    block: BlockId,
    name: String,
}

fn registrations(fd: &Funcdata, arch: &Architecture) -> Vec<Registration> {
    let Some(space) = fd.get_address().get_space().map(Rc::clone) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(id) else {
            continue;
        };
        if op.code() != OpCode::CPUI_CALL {
            continue;
        }
        let Some(index) = fd.get_call_specs_index(id) else {
            continue;
        };
        if fd.get_call_specs(index).get_name() != "runtime.deferproc" {
            continue;
        }
        let Some(block) = op.get_parent() else {
            continue;
        };
        let Some(funcval) = op
            .get_in(2)
            .and_then(|vn| fd.vbank().get(vn))
            .filter(|vn| vn.is_constant() && vn.get_offset() != 0)
        else {
            continue;
        };
        let addr = funcval.get_offset();
        let name = arch
            .symboltab
            .function_display_name_across_scopes(&Address::new(Rc::clone(&space), addr))
            .unwrap_or_else(|| format!("sub_{addr:X}"));
        out.push(Registration {
            addr: op.get_addr().get_offset(),
            block,
            name,
        });
    }
    out
}

/// The blocks reachable from `entry` without entering `avoid`.
fn reachable(fd: &Funcdata, entry: BlockId, avoid: Option<BlockId>) -> BTreeSet<BlockId> {
    let graph = fd.bblocks_ref();
    let mut seen = BTreeSet::new();
    if Some(entry) == avoid {
        return seen;
    }
    seen.insert(entry);
    let mut stack = vec![entry];
    while let Some(b) = stack.pop() {
        let blk = graph.block(b);
        for i in 0..blk.size_out() {
            let next = blk.get_out(i);
            if Some(next) == avoid || !seen.insert(next) {
                continue;
            }
            stack.push(next);
        }
    }
    seen
}

/// The deferred call names that run at each reachable `RETURN` of `fd`, keyed by the
/// return op. A registration reaches a return when its block dominates the return's block:
/// the block is not reachable from the entry once the registration's block is removed.
fn exit_plan(fd: &Funcdata, arch: &Architecture) -> Vec<(OpId, Vec<String>)> {
    let mut regs = registrations(fd, arch);
    trace(format_args!(
        "regs={:?}",
        regs.iter()
            .map(|r| (r.addr, r.block, r.name.clone()))
            .collect::<Vec<_>>()
    ));
    if regs.is_empty() {
        return Vec::new();
    }
    regs.sort_by_key(|r| r.addr);
    let bblocks = fd.bblocks_ref();
    let Some(entry) = bblocks
        .root
        .and_then(|root| bblocks.get_start_block(root).ok())
    else {
        return Vec::new();
    };
    let live = reachable(fd, entry, None);
    trace(format_args!("entry={entry:?} live={}", live.len()));
    let mut returns: Vec<(u64, OpId, BlockId)> = Vec::new();
    for id in fd.obank().iter_alive() {
        let Some(op) = fd.obank().get(id) else {
            continue;
        };
        if op.code() != OpCode::CPUI_RETURN || op.get_halt_type() != 0 {
            continue;
        }
        let Some(block) = op.get_parent() else {
            continue;
        };
        trace(format_args!(
            "ret addr={:x} block={block:?} live={}",
            op.get_addr().get_offset(),
            live.contains(&block)
        ));
        if live.contains(&block) {
            returns.push((op.get_addr().get_offset(), id, block));
        }
    }
    returns.sort_by_key(|r| r.0);
    let mut avoiding: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for reg in &regs {
        avoiding
            .entry(reg.block)
            .or_insert_with(|| reachable(fd, entry, Some(reg.block)));
    }
    let mut plan = Vec::new();
    for (ret_addr, ret, ret_block) in returns {
        let mut events = Vec::new();
        for reg in &regs {
            let dominates = if reg.block == ret_block {
                reg.addr < ret_addr
            } else {
                avoiding
                    .get(&reg.block)
                    .is_some_and(|seen| !seen.contains(&ret_block))
            };
            if dominates {
                events.push(DeferEvent::Register(&reg.name));
            }
        }
        events.push(DeferEvent::Exit);
        let names = deferred_calls_at_exits(&events)
            .into_iter()
            .next()
            .unwrap_or_default();
        if !names.is_empty() {
            plan.push((ret, names.into_iter().map(str::to_string).collect()));
        }
    }
    plan
}

/// The statement texts `option godeferexit` prints before the `RETURN` `ret`: one
/// `name(...)` per deferred call, without the semicolon. Empty unless the option is on,
/// the image is Go, and a registration reaches `ret`.
pub(crate) fn exit_call_lines(fd: &Funcdata, arch: &Architecture, ret: OpId) -> Vec<String> {
    trace(format_args!(
        "go={} opt={}",
        arch.source_lang().is_go(),
        arch.unlace_options.get::<GoDeferExit>().0
    ));
    if !arch.unlace_options.get::<GoDeferExit>().0 || !arch.source_lang().is_go() {
        return Vec::new();
    }
    exit_plan(fd, arch)
        .into_iter()
        .find(|(op, _)| *op == ret)
        .map(|(_, names)| names.into_iter().map(|n| format!("{n}(...)")).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{DeferEvent, deferred_calls_at_exits};

    #[test]
    fn one_defer_runs_at_each_of_two_returns() {
        let events = [
            DeferEvent::Register("unlock"),
            DeferEvent::Exit,
            DeferEvent::Exit,
        ];
        assert_eq!(
            deferred_calls_at_exits(&events),
            vec![vec!["unlock"], vec!["unlock"]]
        );
    }

    #[test]
    fn defers_run_last_registered_first() {
        let events = [
            DeferEvent::Register("close"),
            DeferEvent::Register("unlock"),
            DeferEvent::Exit,
        ];
        assert_eq!(
            deferred_calls_at_exits(&events),
            vec![vec!["unlock", "close"]]
        );
    }

    #[test]
    fn a_defer_registered_after_an_exit_does_not_run_there() {
        let events = [
            DeferEvent::Exit,
            DeferEvent::Register("unlock"),
            DeferEvent::Exit,
        ];
        assert_eq!(
            deferred_calls_at_exits(&events),
            vec![Vec::<&str>::new(), vec!["unlock"]]
        );
    }

    #[test]
    fn no_events_no_exits() {
        assert!(deferred_calls_at_exits(&[]).is_empty());
    }
}
