use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::listing::model::FlowType;

fn straight() -> FlowType {
    FlowType {
        has_fallthrough: true,
        ..Default::default()
    }
}

fn call() -> FlowType {
    FlowType {
        is_call: true,
        has_fallthrough: true,
        ..Default::default()
    }
}

fn jump(conditional: bool) -> FlowType {
    FlowType {
        is_jump: true,
        is_conditional: conditional,
        has_fallthrough: conditional,
        ..Default::default()
    }
}

fn ret() -> FlowType {
    FlowType {
        is_terminal: true,
        ..Default::default()
    }
}

/// `(address, flow, static targets, fall-through)` rows; `ud2` and `int3` are
/// marked by name.
type Row = (u64, FlowType, Vec<u64>, Option<u64>, &'static str);

fn stepper(rows: Vec<Row>) -> impl Fn(u64) -> Option<Step> {
    let rows: BTreeMap<u64, Row> = rows.into_iter().map(|row| (row.0, row)).collect();
    move |vma: u64| {
        rows.get(&vma)
            .map(|(_, flow, flows, fall_through, what)| Step {
                flow: Classified {
                    flow: *flow,
                    flows: flows.clone(),
                    fall_through: *fall_through,
                },
                trap: *what == "ud2",
                breakpoint: *what == "int3",
                slot: (*what == "slot").then_some(0x9000),
            })
    }
}

fn walk(rows: Vec<Row>, start: u64, end: u64, known: &[u64]) -> bool {
    let known: BTreeSet<u64> = known.iter().copied().collect();
    closes_every_path(start, end, &known, &stepper(rows))
}

#[test]
fn a_call_the_extent_ends_after_closes_the_function() {
    let rows = vec![
        (0x0, straight(), vec![], Some(0x2), ""),
        (0x2, call(), vec![0x100], Some(0x7), ""),
    ];
    assert!(walk(rows, 0x0, 0x7, &[]));
}

#[test]
fn a_reachable_return_keeps_the_function_returning() {
    let rows = vec![
        (0x0, jump(true), vec![0x3], Some(0x2), ""),
        (0x2, ret(), vec![], None, ""),
        (0x3, call(), vec![0x100], Some(0x8), ""),
    ];
    assert!(!walk(rows, 0x0, 0x8, &[]));
}

#[test]
fn a_call_that_falls_through_inside_the_extent_returns() {
    let rows = vec![
        (0x0, call(), vec![0x100], Some(0x5), ""),
        (0x5, ret(), vec![], None, ""),
    ];
    assert!(!walk(rows, 0x0, 0x6, &[]));
}

#[test]
fn a_call_to_a_known_no_return_callee_ends_its_path() {
    let rows = vec![
        (0x0, call(), vec![0x100], Some(0x5), ""),
        (0x5, ret(), vec![], None, ""),
    ];
    assert!(walk(rows, 0x0, 0x6, &[0x100]));
    let through_slot = vec![
        (0x0, call(), vec![], Some(0x6), "slot"),
        (0x6, ret(), vec![], None, ""),
    ];
    assert!(walk(through_slot, 0x0, 0x7, &[0x9000]));
}

#[test]
fn a_jump_out_of_the_extent_is_a_tail_call_that_returns() {
    let rows = vec![(0x0, jump(false), vec![0x100], None, "")];
    assert!(!walk(rows.clone(), 0x0, 0x5, &[]));
    assert!(walk(rows, 0x0, 0x5, &[0x100]));
}

#[test]
fn a_function_that_tail_jumps_to_a_concluded_one_is_concluded_in_a_later_round() {
    let rows = vec![
        (0x0, call(), vec![0x100], Some(0x5), ""),
        (0x10, jump(false), vec![0x0], None, ""),
        (0x20, jump(false), vec![0x10], None, ""),
        (0x30, jump(false), vec![0x200], None, ""),
    ];
    let candidates = [(0x0, 0x5), (0x10, 0x12), (0x20, 0x22), (0x30, 0x32)];
    assert_eq!(
        conclude_rounds(&candidates, &BTreeSet::new(), &stepper(rows)),
        BTreeSet::from([0x0, 0x10, 0x20])
    );
}

#[test]
fn a_conditional_jump_that_falls_out_of_the_extent_returns() {
    let rows = vec![
        (0x0, call(), vec![0x100], Some(0x5), ""),
        (0x5, jump(true), vec![0x0], Some(0x7), ""),
    ];
    assert!(!walk(rows, 0x0, 0x7, &[]));
}

#[test]
fn a_trap_ends_a_path_but_does_not_close_the_function() {
    let only_trap = vec![(0x0, jump(false), vec![], None, "ud2")];
    assert!(!walk(only_trap, 0x0, 0x2, &[]));
    let trap_and_sealed = vec![
        (0x0, jump(true), vec![0x4], Some(0x2), ""),
        (0x2, jump(false), vec![], None, "ud2"),
        (0x4, call(), vec![0x100], Some(0x9), ""),
    ];
    assert!(walk(trap_and_sealed, 0x0, 0x9, &[]));
}

#[test]
fn a_breakpoint_continues_to_its_fall_through() {
    let rows = vec![
        (0x0, call(), vec![0x100], Some(0x5), ""),
        (0x5, ret(), vec![], None, "int3"),
        (0x6, ret(), vec![], None, ""),
    ];
    assert!(!walk(rows, 0x0, 0x7, &[]));
}

#[test]
fn an_unresolved_jump_or_an_undecodable_byte_returns() {
    let computed = FlowType {
        is_jump: true,
        is_computed: true,
        is_indirect: true,
        ..Default::default()
    };
    let switch = vec![
        (0x0, computed, vec![], None, ""),
        (0x2, call(), vec![0x100], Some(0x7), ""),
    ];
    assert!(!walk(switch, 0x0, 0x7, &[]));
    let gap = vec![(0x0, straight(), vec![], Some(0x2), "")];
    assert!(!walk(gap, 0x0, 0x7, &[]));
}

#[test]
fn a_sweep_finds_a_return_only_where_an_instruction_starts() {
    // `mov rbx, rax` (48 89 c3) holds a C3 byte that is no return.
    assert!(!sweeps_to_return(64, &[0x48, 0x89, 0xc3, 0xe8, 0, 0, 0, 0]));
    assert!(sweeps_to_return(64, &[0x48, 0x89, 0xc3, 0xc3]));
    assert!(sweeps_to_return(64, &[0xf3, 0xc3]));
    // `vzeroupper` is a VEX encoding the length decoder does not know: the walk
    // decides.
    assert!(!sweeps_to_return(64, &[0xc5, 0xf8, 0x77, 0xc3]));
}
