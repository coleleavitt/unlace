//! Tests for the `loopcondhoist counted` head test.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};
use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use super::*;
use crate::context::{ArchContext, TypeOp};
use crate::funcdata::Funcdata;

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

fn ram(fd: &Funcdata, off: u64) -> Address {
    Address::new(
        Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap()),
        off,
    )
}

fn new_block(fd: &mut Funcdata, off: u64) -> BlockId {
    let root = fd.bblocks_root_pub();
    let bl = fd.bblocks_mut().new_block_basic(root);
    let a = ram(fd, off);
    fd.set_basic_block_range(bl, &a, &a);
    bl
}

/// `code(inputs)` appended to `bl` at `at`, into a temporary of `size` when
/// `size` is not 0.
fn op(
    fd: &mut Funcdata,
    bl: BlockId,
    at: u64,
    code: OpCode,
    inputs: &[VarnodeId],
    size: int4,
) -> Option<VarnodeId> {
    let o = fd.new_op(inputs.len() as int4, ram(fd, at));
    fd.op_set_opcode(o, TypeOp::new(code, 0, "op"));
    for (i, &vn) in inputs.iter().enumerate() {
        fd.op_set_input(o, vn, i as int4).unwrap();
    }
    let out = (size != 0).then(|| fd.new_unique_out(size, o).unwrap());
    fd.op_insert_end(o, bl);
    out
}

/// The frame slot `*(fp - 4)` as a fresh address computation in `bl`.
fn slot(fd: &mut Funcdata, bl: BlockId, at: u64, fp: VarnodeId) -> VarnodeId {
    let disp = fd.new_constant(8, 0xffff_ffff_ffff_fffc);
    op(fd, bl, at, OpCode::CPUI_INT_ADD, &[fp, disp], 8).unwrap()
}

/// `while (i < 10) { body } after`, with `i` a frame slot the head loads, and
/// `i++` stored back in the body when `in_body`, in `after` otherwise.
fn counted_loop(in_body: bool) -> (Funcdata, BlockId) {
    let mut fd = build_fd();
    let entry = new_block(&mut fd, 0x1000);
    let head = new_block(&mut fd, 0x1010);
    let body = new_block(&mut fd, 0x1020);
    let after = new_block(&mut fd, 0x1030);
    for (from, to) in [(entry, head), (head, body), (head, after), (body, head)] {
        fd.bblocks_mut().add_edge(from, to);
    }
    let root = fd.bblocks_root_pub();
    fd.bblocks_mut().set_start_block(root, entry);
    let spc = fd.new_constant(8, 2);
    let fp_at = ram(&fd, 0x28);
    let fp = fd.new_varnode(8, &fp_at, None);
    let fp = fd.set_input_varnode(fp).unwrap();
    let ptr = slot(&mut fd, head, 0x1010, fp);
    let i = op(&mut fd, head, 0x1010, OpCode::CPUI_LOAD, &[spc, ptr], 4).unwrap();
    let ten = fd.new_constant(4, 10);
    let less = op(&mut fd, head, 0x1014, OpCode::CPUI_INT_SLESS, &[i, ten], 1).unwrap();
    let dest = fd.new_constant(8, 0x1030);
    op(
        &mut fd,
        head,
        0x1018,
        OpCode::CPUI_CBRANCH,
        &[dest, less],
        0,
    );
    let at = if in_body { body } else { after };
    let ptr = slot(&mut fd, at, 0x1040, fp);
    let old = op(&mut fd, at, 0x1040, OpCode::CPUI_LOAD, &[spc, ptr], 4).unwrap();
    let one = fd.new_constant(4, 1);
    let new = op(&mut fd, at, 0x1044, OpCode::CPUI_INT_ADD, &[old, one], 4).unwrap();
    let ptr = slot(&mut fd, at, 0x1048, fp);
    op(&mut fd, at, 0x1048, OpCode::CPUI_STORE, &[spc, ptr, new], 0);
    fd.structure_reset();
    (fd, head)
}

#[test]
fn a_frame_slot_the_loop_steps_is_a_counter() {
    let (fd, head) = counted_loop(true);
    assert!(is_counted_head(&fd, head));
}

#[test]
fn a_frame_slot_stepped_only_after_the_loop_is_not_a_counter() {
    let (fd, head) = counted_loop(false);
    assert!(!is_counted_head(&fd, head));
}
