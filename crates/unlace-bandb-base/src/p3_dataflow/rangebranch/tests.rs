//! Tests for `RuleRangeBranch` (unlace `rangebranch`): a comparison its inputs'
//! ranges decide folds to a constant, only with the option on.

use unlace_num::opcodes::OpCode;

use super::*;
use crate::action::Rule;
use crate::valrange::RangeLoop;
use crate::valrange::fixtures::*;

fn fd(on: bool, loops: bool) -> Funcdata {
    build_fd_with(|ctx| {
        ctx.unlace_options.set(RangeBranch(on));
        ctx.unlace_options.set(RangeLoop(loops));
    })
}

fn folded_to(fd: &Funcdata, op: OpId) -> Option<u64> {
    let o = fd.obank().get(op)?;
    if o.code() != OpCode::CPUI_COPY {
        return None;
    }
    fd.vbank().get(o.get_in(0)?).map(|v| v.get_offset())
}

#[test]
fn a_test_an_enclosing_test_decides_folds() {
    let mut fd = fd(true, false);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 10);
    let k = konst(&mut fd, 4, 20);
    let (inner, _) = op(&mut fd, yes, OpCode::CPUI_INT_SLESS, &[x, k], 1);
    fd.structure_reset();
    assert_eq!(
        RuleRangeBranch::new("unreachable").apply_op(inner, &mut fd),
        1
    );
    assert_eq!(folded_to(&fd, inner), Some(1));
}

/// `low = x & 7; low == 8`, with `x` also read elsewhere when `shared`.
fn masked_compare(shared: bool) -> (Funcdata, OpId) {
    let mut fd = fd(true, false);
    let x = input(&mut fd, 0x40, 4);
    let b = block(&mut fd);
    let m = konst(&mut fd, 4, 7);
    let low = val(&mut fd, b, OpCode::CPUI_INT_AND, &[x, m], 4);
    let k = konst(&mut fd, 4, 8);
    let (eq, _) = op(&mut fd, b, OpCode::CPUI_INT_EQUAL, &[low, k], 1);
    if shared {
        op(&mut fd, b, OpCode::CPUI_COPY, &[x], 4);
    }
    fd.structure_reset();
    (fd, eq)
}

#[test]
fn a_masked_value_compared_past_its_mask_folds() {
    let (mut fd, eq) = masked_compare(true);
    assert_eq!(RuleRangeBranch::new("unreachable").apply_op(eq, &mut fd), 1);
    assert_eq!(folded_to(&fd, eq), Some(0));
}

#[test]
fn the_last_reader_of_a_parameter_is_kept() {
    let (mut fd, eq) = masked_compare(false);
    assert_eq!(RuleRangeBranch::new("unreachable").apply_op(eq, &mut fd), 0);
    assert_eq!(fd.obank().get(eq).unwrap().code(), OpCode::CPUI_INT_EQUAL);
}

#[test]
fn an_undecided_comparison_is_kept() {
    let mut fd = fd(true, false);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 10);
    let k = konst(&mut fd, 4, 5);
    let (inner, _) = op(&mut fd, yes, OpCode::CPUI_INT_LESS, &[x, k], 1);
    fd.structure_reset();
    assert_eq!(
        RuleRangeBranch::new("unreachable").apply_op(inner, &mut fd),
        0
    );
    assert_eq!(fd.obank().get(inner).unwrap().code(), OpCode::CPUI_INT_LESS);
}

#[test]
fn the_option_gates_the_rule() {
    let mut fd = fd(false, false);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 10);
    let k = konst(&mut fd, 4, 20);
    let (inner, _) = op(&mut fd, yes, OpCode::CPUI_INT_LESS, &[x, k], 1);
    fd.structure_reset();
    assert_eq!(
        RuleRangeBranch::new("unreachable").apply_op(inner, &mut fd),
        0
    );
}

/// `for (i = 0; i < 10; i++) if (i == 10) ...`: the inner test needs the loop
/// counter's range, so it folds only with `rangeloop`.
fn loop_with_inner_test(loops: bool) -> (Funcdata, OpId) {
    let mut fd = fd(true, loops);
    let entry = block(&mut fd);
    let header = block(&mut fd);
    let exit = block(&mut fd);
    let body = block(&mut fd);
    fd.bblocks_mut().add_edge(entry, header);
    fd.bblocks_mut().add_edge(header, exit);
    fd.bblocks_mut().add_edge(header, body);
    fd.bblocks_mut().add_edge(body, header);
    let zero = konst(&mut fd, 4, 0);
    let (phi, i) = op(&mut fd, header, OpCode::CPUI_MULTIEQUAL, &[zero, zero], 4);
    let i = i.unwrap();
    let k10 = konst(&mut fd, 4, 10);
    let c = val(&mut fd, header, OpCode::CPUI_INT_LESS, &[i, k10], 1);
    cbranch(&mut fd, header, c);
    let one = konst(&mut fd, 4, 1);
    let next = val(&mut fd, body, OpCode::CPUI_INT_ADD, &[i, one], 4);
    let k11 = konst(&mut fd, 4, 11);
    let (inner, _) = op(&mut fd, exit, OpCode::CPUI_INT_EQUAL, &[i, k11], 1);
    fd.op_set_input(phi, next, 1).unwrap();
    fd.structure_reset();
    (fd, inner)
}

#[test]
fn a_loop_counter_test_after_the_loop_folds_with_rangeloop() {
    let (mut fd, inner) = loop_with_inner_test(true);
    assert_eq!(
        RuleRangeBranch::new("unreachable").apply_op(inner, &mut fd),
        1
    );
    assert_eq!(folded_to(&fd, inner), Some(0));
    let (mut fd, inner) = loop_with_inner_test(false);
    assert_eq!(
        RuleRangeBranch::new("unreachable").apply_op(inner, &mut fd),
        0
    );
}
