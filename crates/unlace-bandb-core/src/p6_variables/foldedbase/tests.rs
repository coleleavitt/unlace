//! Tests for what an indexed base's uses say, on a hand-built `Funcdata`. The
//! end-to-end witnesses are `tests/stages/stackextent.toml`.

use super::*;

use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};

use crate::context::{ArchContext, TypeOp};

fn build_fd() -> Funcdata {
    let mut m = AddrSpaceManager::new();
    m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
        .unwrap();
    m.insert_space(Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "register",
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
    let reg = Rc::clone(glb.manage().get_space_by_name("register").unwrap());
    Funcdata::new(
        "func",
        "func",
        glb,
        Address::new(reg, 0x1000),
        0x1000_0000,
        0x40,
    )
    .unwrap()
}

fn at(fd: &Funcdata, off: u64) -> Address {
    let reg = fd
        .get_arch()
        .manage()
        .get_space_by_name("register")
        .unwrap();
    Address::new(Rc::clone(reg), off)
}

/// The function's input in the register at `off`.
fn input(fd: &mut Funcdata, off: u64) -> VarnodeId {
    let a = at(fd, off);
    let vn = fd.new_varnode(8, &a, None);
    fd.set_input_varnode(vn).expect("input")
}

/// A live `<opc>(inputs)` in the function's one basic block.
fn op(fd: &mut Funcdata, opc: OpCode, inputs: &[VarnodeId]) -> OpId {
    let a = at(fd, 0x2000);
    let op = fd.new_op(inputs.len() as int4, a);
    fd.op_set_opcode(op, TypeOp::new(opc, 0, format!("{opc:?}")));
    for (i, &vn) in inputs.iter().enumerate() {
        fd.op_set_input(op, vn, i as int4).expect("input");
    }
    let root = fd.bblocks_ref().root.expect("bblocks root");
    let bl = match fd.bblocks_ref().block(root).get_size() {
        0 => fd.bblocks_mut().new_block_basic(root),
        _ => fd.bblocks_ref().block(root).get_block(0),
    };
    fd.op_insert(op, bl, None);
    op
}

#[test]
fn a_base_only_compared_is_told_from_one_that_escapes() {
    let mut fd = build_fd();
    // A loop's end address, compared against the walking pointer.
    let end = input(&mut fd, 0x20);
    let walk = input(&mut fd, 0x28);
    op(&mut fd, OpCode::CPUI_INT_NOTEQUAL, &[walk, end]);
    let uses = base_uses(&fd, end).expect("compared");
    assert!(uses.compared && uses.accesses.is_empty());
    // Handed to a call as well, it may be read or written there.
    let target = fd.new_constant(8, 0x4000);
    op(&mut fd, OpCode::CPUI_CALL, &[target, end]);
    assert!(base_uses(&fd, end).is_none());
}
