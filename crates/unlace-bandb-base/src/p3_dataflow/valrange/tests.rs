//! Unit tests for the value-range engine: definition ranges, branch facts on
//! controlled blocks and on edges, comparisons against other variables, and
//! loop-carried values with and without option `rangeloop`.

use super::fixtures::*;
use super::*;

#[test]
fn a_branch_bounds_its_variable_on_both_edges() {
    let mut fd = build_fd();
    let x = input(&mut fd, 0x40, 4);
    let (head, no, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 10);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    assert_eq!(bounds(vr.range_at(x, yes)), Some((0, 9)));
    assert_eq!(bounds(vr.range_at(x, no)), Some((10, 0xffff_ffff)));
    assert_eq!(vr.range_at(x, head), None);
}

#[test]
fn a_definition_pushes_its_inputs_forward() {
    let mut fd = build_fd();
    let x = input(&mut fd, 0x40, 4);
    let b = block(&mut fd);
    let m = konst(&mut fd, 4, 0xf);
    let one = konst(&mut fd, 4, 1);
    let masked = val(&mut fd, b, OpCode::CPUI_INT_AND, &[x, m], 4);
    let sum = val(&mut fd, b, OpCode::CPUI_INT_ADD, &[masked, one], 4);
    let wide = val(&mut fd, b, OpCode::CPUI_INT_ZEXT, &[sum], 8);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    assert_eq!(bounds(vr.range_at(masked, b)), Some((0, 15)));
    assert_eq!(bounds(vr.range_at(sum, b)), Some((1, 16)));
    assert_eq!(bounds(vr.range_at(wide, b)), Some((1, 16)));
}

#[test]
fn a_fact_reaches_the_value_a_copy_chain_defined() {
    let mut fd = build_fd();
    let x = input(&mut fd, 0x40, 4);
    let entry = block(&mut fd);
    let k = konst(&mut fd, 4, 5);
    let y = val(&mut fd, entry, OpCode::CPUI_INT_ADD, &[x, k], 4);
    let (head, _, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, y, 10);
    fd.bblocks_mut().add_edge(entry, head);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    // y in [0, 10) means x in [-5, 5): a wrapping range, so no unsigned bounds
    // but still a decided comparison.
    let r = vr.range_at(x, yes).expect("x bounded");
    assert!(r.contains_val(0xffff_fffb) && r.contains_val(4) && !r.contains_val(5));
}

#[test]
fn comparisons_decided_by_ranges() {
    let mut fd = build_fd();
    let x = input(&mut fd, 0x40, 4);
    let (_, no, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 10);
    let k20 = konst(&mut fd, 4, 20);
    let k15 = konst(&mut fd, 4, 15);
    let k3 = konst(&mut fd, 4, 3);
    let (lt20, _) = op(&mut fd, yes, OpCode::CPUI_INT_LESS, &[x, k20], 1);
    let (eq15, _) = op(&mut fd, yes, OpCode::CPUI_INT_EQUAL, &[x, k15], 1);
    let (lt3, _) = op(&mut fd, yes, OpCode::CPUI_INT_LESS, &[x, k3], 1);
    let (le3, _) = op(&mut fd, no, OpCode::CPUI_INT_LESSEQUAL, &[x, k3], 1);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    assert_eq!(vr.decide_compare(lt20), Some(true));
    assert_eq!(vr.decide_compare(eq15), Some(false));
    assert_eq!(vr.decide_compare(lt3), None);
    assert_eq!(vr.decide_compare(le3), Some(false));
}

#[test]
fn a_comparison_against_a_bounded_variable_bounds_both() {
    let mut fd = build_fd();
    let i = input(&mut fd, 0x40, 4);
    let b = input(&mut fd, 0x48, 1);
    let entry = block(&mut fd);
    let n = val(&mut fd, entry, OpCode::CPUI_INT_ZEXT, &[b], 4);
    let head = block(&mut fd);
    let no = block(&mut fd);
    let yes = block(&mut fd);
    fd.bblocks_mut().add_edge(entry, head);
    fd.bblocks_mut().add_edge(head, no);
    fd.bblocks_mut().add_edge(head, yes);
    let c = val(&mut fd, head, OpCode::CPUI_INT_LESS, &[i, n], 1);
    cbranch(&mut fd, head, c);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    assert_eq!(bounds(vr.range_at(i, yes)), Some((0, 254)));
    assert_eq!(bounds(vr.range_at(n, yes)), Some((1, 255)));
    assert_eq!(vr.range_at(i, no), None);
}

#[test]
fn both_sides_of_a_true_conjunction_hold() {
    let mut fd = build_fd();
    let x = input(&mut fd, 0x40, 4);
    let y = input(&mut fd, 0x48, 4);
    let head = block(&mut fd);
    let no = block(&mut fd);
    let yes = block(&mut fd);
    fd.bblocks_mut().add_edge(head, no);
    fd.bblocks_mut().add_edge(head, yes);
    let k8 = konst(&mut fd, 4, 8);
    let k0 = konst(&mut fd, 4, 0);
    let a = val(&mut fd, head, OpCode::CPUI_INT_LESS, &[x, k8], 1);
    let b = val(&mut fd, head, OpCode::CPUI_INT_EQUAL, &[y, k0], 1);
    let both = val(&mut fd, head, OpCode::CPUI_BOOL_AND, &[a, b], 1);
    cbranch(&mut fd, head, both);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    assert_eq!(bounds(vr.range_at(x, yes)), Some((0, 7)));
    assert_eq!(bounds(vr.range_at(y, yes)), Some((0, 0)));
    assert_eq!(bounds(vr.range_at(a, yes)), Some((1, 1)));
    assert_eq!(vr.range_at(x, no), None);
}

#[test]
fn a_join_is_the_union_of_its_arms() {
    let mut fd = build_fd();
    let x = input(&mut fd, 0x40, 4);
    let (head, no, yes) = guard(&mut fd, OpCode::CPUI_INT_LESS, x, 10);
    let _ = head;
    let join_bl = block(&mut fd);
    fd.bblocks_mut().add_edge(no, join_bl);
    fd.bblocks_mut().add_edge(yes, join_bl);
    let k3 = konst(&mut fd, 4, 3);
    let k7 = konst(&mut fd, 4, 7);
    let phi = val(&mut fd, join_bl, OpCode::CPUI_MULTIEQUAL, &[k3, k7], 4);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    assert_eq!(bounds(vr.range_at(phi, join_bl)), Some((3, 7)));
}

/// `entry -> header; header: i = phi(0, i'); if (i < 10) body else exit;
/// body: i' = i + 1 -> header`.  Returns `(i, i', body, exit)`.
fn counted_loop(fd: &mut Funcdata) -> (VarnodeId, VarnodeId, BlockId, BlockId) {
    let entry = block(fd);
    let header = block(fd);
    let exit = block(fd);
    let body = block(fd);
    fd.bblocks_mut().add_edge(entry, header);
    fd.bblocks_mut().add_edge(header, exit);
    fd.bblocks_mut().add_edge(header, body);
    fd.bblocks_mut().add_edge(body, header);
    let zero = konst(fd, 4, 0);
    let (phi, i) = op(fd, header, OpCode::CPUI_MULTIEQUAL, &[zero, zero], 4);
    let i = i.unwrap();
    let k10 = konst(fd, 4, 10);
    let c = val(fd, header, OpCode::CPUI_INT_LESS, &[i, k10], 1);
    cbranch(fd, header, c);
    let one = konst(fd, 4, 1);
    let next = val(fd, body, OpCode::CPUI_INT_ADD, &[i, one], 4);
    fd.op_set_input(phi, next, 1).unwrap();
    (i, next, body, exit)
}

#[test]
fn a_counted_loop_bounds_its_counter_when_loops_are_solved() {
    let mut fd = build_fd();
    let (i, next, body, exit) = counted_loop(&mut fd);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, true);
    assert_eq!(bounds(vr.range_at(i, body)), Some((0, 9)));
    assert_eq!(bounds(vr.range_at(next, body)), Some((1, 10)));
    assert_eq!(bounds(vr.range_at(i, exit)), Some((10, 10)));
}

#[test]
fn a_loop_carried_value_is_unbounded_without_rangeloop() {
    let mut fd = build_fd();
    let (i, _, body, exit) = counted_loop(&mut fd);
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, false);
    // Only the guard bounds it.
    assert_eq!(bounds(vr.range_at(i, body)), Some((0, 9)));
    assert_eq!(bounds(vr.range_at(i, exit)), Some((10, 0xffff_ffff)));
}

#[test]
fn an_unguarded_loop_counter_stays_unbounded() {
    let mut fd = build_fd();
    let entry = block(&mut fd);
    let header = block(&mut fd);
    fd.bblocks_mut().add_edge(entry, header);
    fd.bblocks_mut().add_edge(header, header);
    let zero = konst(&mut fd, 4, 0);
    let (phi, i) = op(&mut fd, header, OpCode::CPUI_MULTIEQUAL, &[zero, zero], 4);
    let i = i.unwrap();
    let one = konst(&mut fd, 4, 1);
    let next = val(&mut fd, header, OpCode::CPUI_INT_ADD, &[i, one], 4);
    fd.op_set_input(phi, next, 1).unwrap();
    fd.structure_reset();
    let mut vr = ValueRanges::with_loops(&fd, true);
    assert_eq!(vr.range_at(i, header), None);
}

#[test]
fn signed_and_unsigned_bounds() {
    let r = CircleRange::new(0xfe, 0x03, 1, 1);
    assert_eq!(ubounds(&r), Some((0, 0xff)));
    assert_eq!(sbounds(&r), Some((-2, 2)));
    let r = CircleRange::new(0x10, 0x20, 1, 1);
    assert_eq!(ubounds(&r), Some((0x10, 0x1f)));
    assert_eq!(possible_bits(&r), 0x1f);
}
