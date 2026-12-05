//! The IR verifier on hand-built CFGs: one clean function that reports nothing, and one
//! function per broken invariant (a read its definition does not dominate, a phi with the
//! wrong number of inputs, a phi input from the wrong edge, a read before its definition in
//! one block, a varnode written by two ops).

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};
use unlace_num::opcodes::OpCode;

use super::{verify_dataflow, verify_funcdata};
use crate::context::{ArchContext, BlockId, OpId, TypeOp, VarnodeId};
use crate::funcdata::Funcdata;
use crate::op::pcodeop_flags;

fn build_fd() -> Funcdata {
    let mut m = AddrSpaceManager::new();
    m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    m.insert_space(Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "ram",
        false,
        8,
        1,
        2,
        addrspace_flags::hasphysical,
        1,
        1,
    )))
    .unwrap();
    let glb = Rc::new(ArchContext::new(m));
    let ram = Rc::clone(glb.manage().get_space_by_name("ram").unwrap());
    Funcdata::new(
        "func",
        "func",
        glb,
        Address::new(ram, 0x1000),
        0x1000_0000,
        0x40,
    )
    .unwrap()
}

/// Appends `outs = opc(ins)` to the end of `bl`, alive and wired like a lifted op.
fn emit(fd: &mut Funcdata, bl: BlockId, opc: OpCode, ins: &[VarnodeId]) -> (OpId, VarnodeId) {
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let op = fd.new_op(ins.len() as i32, Address::new(ram, 0x1000));
    let flags = match opc {
        OpCode::CPUI_MULTIEQUAL => pcodeop_flags::marker,
        OpCode::CPUI_COPY => pcodeop_flags::unary,
        _ => pcodeop_flags::binary,
    };
    fd.obank_mut()
        .change_opcode(op, TypeOp::new(opc, flags, format!("{opc:?}")));
    fd.obank_mut().mark_alive(op);
    fd.bb_insert_op(op, bl, None);
    for (slot, &vn) in ins.iter().enumerate() {
        fd.op_set_input(op, vn, slot as i32).unwrap();
    }
    let out = fd.new_unique_out(4, op).unwrap();
    (op, out)
}

/// `entry -> {left, right} -> join`, with `x = COPY(1)` in the entry and `l = COPY(x)`,
/// `r = COPY(x)` on the two arms. Edges into the join are added left first, so phi slot 0
/// is the left arm and slot 1 the right.
struct Diamond {
    fd: Funcdata,
    join: BlockId,
    x: VarnodeId,
    l: VarnodeId,
    r: VarnodeId,
}

fn diamond() -> Diamond {
    let mut fd = build_fd();
    let root = fd.bblocks_root_pub();
    let entry = fd.bblocks_mut().new_block_basic(root);
    let left = fd.bblocks_mut().new_block_basic(root);
    let right = fd.bblocks_mut().new_block_basic(root);
    let join = fd.bblocks_mut().new_block_basic(root);
    fd.bblocks_mut().add_edge(entry, left);
    fd.bblocks_mut().add_edge(entry, right);
    fd.bblocks_mut().add_edge(left, join);
    fd.bblocks_mut().add_edge(right, join);
    fd.bblocks_mut().set_start_block(root, entry);
    let one = fd.new_constant(4, 1);
    let (_, x) = emit(&mut fd, entry, OpCode::CPUI_COPY, &[one]);
    let (_, l) = emit(&mut fd, left, OpCode::CPUI_COPY, &[x]);
    let (_, r) = emit(&mut fd, right, OpCode::CPUI_COPY, &[x]);
    Diamond { fd, join, x, l, r }
}

fn message(result: Result<(), super::VerifyError>) -> String {
    result.expect_err("the verifier should report a break").0
}

#[test]
fn a_well_formed_diamond_reports_nothing() {
    let mut d = diamond();
    let join = d.join;
    let (_, p) = emit(&mut d.fd, join, OpCode::CPUI_MULTIEQUAL, &[d.l, d.r]);
    emit(&mut d.fd, join, OpCode::CPUI_COPY, &[p]);
    assert_eq!(verify_funcdata(&d.fd), Ok(()));
    assert_eq!(verify_dataflow(&d.fd), Ok(()));
}

#[test]
fn a_read_its_definition_does_not_dominate_is_reported() {
    // `l` is defined only on the left arm, so the join cannot read it directly.
    let mut d = diamond();
    let join = d.join;
    emit(&mut d.fd, join, OpCode::CPUI_COPY, &[d.l]);
    assert_eq!(verify_funcdata(&d.fd), Ok(()));
    assert!(message(verify_dataflow(&d.fd)).contains("does not reach it"));
}

#[test]
fn a_read_before_its_definition_in_one_block_is_reported() {
    let mut fd = build_fd();
    let root = fd.bblocks_root_pub();
    let only = fd.bblocks_mut().new_block_basic(root);
    fd.bblocks_mut().set_start_block(root, only);
    let one = fd.new_constant(4, 1);
    let (def, t) = emit(&mut fd, only, OpCode::CPUI_COPY, &[one]);
    // The reader goes in front of the definition it reads.
    let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
    let reader = fd.new_op(1, Address::new(ram, 0x1000));
    fd.obank_mut().change_opcode(
        reader,
        TypeOp::new(OpCode::CPUI_COPY, pcodeop_flags::unary, "COPY".to_string()),
    );
    fd.obank_mut().mark_alive(reader);
    fd.bb_insert_op(reader, only, Some(def));
    fd.op_set_input(reader, t, 0).unwrap();
    fd.new_unique_out(4, reader).unwrap();
    assert_eq!(verify_funcdata(&fd), Ok(()));
    assert!(message(verify_dataflow(&fd)).contains("does not reach it"));
}

#[test]
fn a_phi_with_too_many_inputs_is_reported() {
    let mut d = diamond();
    let join = d.join;
    emit(&mut d.fd, join, OpCode::CPUI_MULTIEQUAL, &[d.l, d.r, d.x]);
    let text = message(verify_dataflow(&d.fd));
    assert!(text.starts_with("phi "), "{text}");
    assert!(text.ends_with("has 3 inputs for 2 predecessors"), "{text}");
}

#[test]
fn a_phi_with_too_few_inputs_is_reported() {
    let mut d = diamond();
    let join = d.join;
    emit(&mut d.fd, join, OpCode::CPUI_MULTIEQUAL, &[d.l]);
    let text = message(verify_dataflow(&d.fd));
    assert!(text.ends_with("has 1 inputs for 2 predecessors"), "{text}");
}

#[test]
fn a_phi_input_from_the_wrong_edge_is_reported() {
    // Slot 0 is the left arm's edge, but the value is the right arm's.
    let mut d = diamond();
    let join = d.join;
    emit(&mut d.fd, join, OpCode::CPUI_MULTIEQUAL, &[d.r, d.l]);
    let text = message(verify_dataflow(&d.fd));
    assert!(
        text.contains("does not dominate that predecessor"),
        "{text}"
    );
}

#[test]
fn a_varnode_written_by_two_ops_is_reported() {
    let mut d = diamond();
    let join = d.join;
    let (_, dup) = emit(&mut d.fd, join, OpCode::CPUI_COPY, &[d.x]);
    let (second, _) = emit(&mut d.fd, join, OpCode::CPUI_COPY, &[d.x]);
    d.fd.obank_mut()
        .get_mut(second)
        .unwrap()
        .set_output(Some(dup));
    let text = message(verify_funcdata(&d.fd));
    assert!(text.contains("has definition"), "{text}");
}
