//! Tests for `RuleRangeMask` (unlace `rangemask`): masks and truncate-and-extend
//! pairs the value's range makes redundant become copies.

use unlace_num::opcodes::OpCode;

use super::*;
use crate::action::Rule;
use crate::valrange::fixtures::*;

fn fd(on: bool) -> Funcdata {
    build_fd_with(|ctx| ctx.unlace_options.set(RangeMask(on)))
}

fn copy_of(fd: &Funcdata, op: OpId) -> Option<VarnodeId> {
    let o = fd.obank().get(op)?;
    (o.code() == OpCode::CPUI_COPY && o.num_input() == 1)
        .then(|| o.get_in(0))
        .flatten()
}

#[test]
fn a_mask_over_a_guarded_value_goes() {
    let mut fd = fd(true);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 100);
    let m = konst(&mut fd, 4, 0x7f);
    let (and, _) = op(&mut fd, yes, OpCode::CPUI_INT_AND, &[x, m], 4);
    fd.structure_reset();
    assert_eq!(RuleRangeMask::new("unreachable").apply_op(and, &mut fd), 1);
    assert_eq!(copy_of(&fd, and), Some(x));
}

#[test]
fn a_mask_that_cuts_the_range_stays() {
    let mut fd = fd(true);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 200);
    let m = konst(&mut fd, 4, 0x7f);
    let (and, _) = op(&mut fd, yes, OpCode::CPUI_INT_AND, &[x, m], 4);
    fd.structure_reset();
    assert_eq!(RuleRangeMask::new("unreachable").apply_op(and, &mut fd), 0);
    assert_eq!(fd.obank().get(and).unwrap().code(), OpCode::CPUI_INT_AND);
}

#[test]
fn a_truncate_and_zero_extend_of_a_small_value_goes() {
    let mut fd = fd(true);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 0x100);
    let zero = konst(&mut fd, 4, 0);
    let piece = val(&mut fd, yes, OpCode::CPUI_SUBPIECE, &[x, zero], 1);
    let (ext, _) = op(&mut fd, yes, OpCode::CPUI_INT_ZEXT, &[piece], 4);
    fd.structure_reset();
    assert_eq!(RuleRangeMask::new("unreachable").apply_op(ext, &mut fd), 1);
    assert_eq!(copy_of(&fd, ext), Some(x));
}

#[test]
fn a_sign_extend_needs_the_signed_range_to_fit() {
    // 0 <= x < 0x80 fits a signed byte; 0 <= x < 0x100 does not.
    for (k, folds) in [(0x80, 1), (0x100, 0)] {
        let mut fd = fd(true);
        let x = input(&mut fd, 0x40, 4);
        let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, k);
        let zero = konst(&mut fd, 4, 0);
        let piece = val(&mut fd, yes, OpCode::CPUI_SUBPIECE, &[x, zero], 1);
        let (ext, _) = op(&mut fd, yes, OpCode::CPUI_INT_SEXT, &[piece], 4);
        fd.structure_reset();
        assert_eq!(
            RuleRangeMask::new("unreachable").apply_op(ext, &mut fd),
            folds,
            "x < {k:#x}"
        );
    }
}

#[test]
fn the_option_gates_the_rule() {
    let mut fd = fd(false);
    let x = input(&mut fd, 0x40, 4);
    let (_, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 100);
    let m = konst(&mut fd, 4, 0x7f);
    let (and, _) = op(&mut fd, yes, OpCode::CPUI_INT_AND, &[x, m], 4);
    fd.structure_reset();
    assert_eq!(RuleRangeMask::new("unreachable").apply_op(and, &mut fd), 0);
}
