//! Hand-built flow graphs for `detect_flattened_dispatch`.
//!
//! Each graph is a dispatcher head that compares one state varnode against
//! constants along a chain, with case blocks that loop back to the head and a
//! default block that returns. The expected map is written from the graph, not
//! from the detector.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};
use unlace_num::opcodes::OpCode;

use crate::context::{ArchContext, BlockId, OpId, TypeOp, VarnodeId};
use crate::funcdata::Funcdata;
use crate::op::pcodeop_flags;

use super::detect_flattened_dispatch;

fn build_manager() -> AddrSpaceManager {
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
    m.set_default_code_space(2).unwrap();
    m
}

fn build_fd() -> Funcdata {
    let glb = Rc::new(ArchContext::new(build_manager()));
    let ram = Rc::clone(glb.manage().get_space_by_name("ram").unwrap());
    let addr = Address::new(ram, 0x1000);
    Funcdata::new("func", "func", glb, addr, 0x10000000, 0x40).unwrap()
}

fn ram_space(fd: &Funcdata) -> Rc<AddrSpace> {
    Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap())
}

fn mk_block(fd: &mut Funcdata) -> BlockId {
    let root = fd.bblocks_root_pub();
    fd.bblocks_mut().new_block_basic(root)
}

/// Append `CMP(state, value)` and the `CBRANCH` that reads it to block `bl`.
/// The caller adds the block's out edges afterwards: the false edge first, then
/// the true edge, which is the order `get_false_out` and `get_true_out` read.
fn compare_tail(
    fd: &mut Funcdata,
    bl: BlockId,
    state: VarnodeId,
    value: u64,
    equal: bool,
    off: u64,
) {
    let ram = ram_space(fd);
    let konst = fd.new_constant(4, value);
    let opc = if equal {
        OpCode::CPUI_INT_EQUAL
    } else {
        OpCode::CPUI_INT_NOTEQUAL
    };
    let cmp = mk_op(fd, 2, off, opc);
    fd.op_set_input(cmp, state, 0).unwrap();
    fd.op_set_input(cmp, konst, 1).unwrap();
    let cond = fd.new_varnode(1, &Address::new(Rc::clone(&ram), off + 0x80), None);
    fd.op_set_output(cmp, cond).unwrap();
    fd.op_insert_end(cmp, bl);

    let dest = fd.new_constant(8, off);
    let br = mk_op(fd, 2, off + 0x10, OpCode::CPUI_CBRANCH);
    fd.op_set_input(br, dest, 0).unwrap();
    fd.op_set_input(br, cond, 1).unwrap();
    fd.op_insert_end(br, bl);
}

fn mk_op(fd: &mut Funcdata, inputs: i32, off: u64, opc: OpCode) -> OpId {
    let ram = ram_space(fd);
    let op = fd.new_op(inputs, Address::new(ram, off));
    let flags = match opc {
        OpCode::CPUI_CBRANCH => pcodeop_flags::branch,
        _ => 0,
    };
    fd.obank_mut()
        .change_opcode(op, TypeOp::new(opc, flags, format!("{opc:?}")));
    op
}

/// Two-link chain: `head` tests `state == 1` and falls to `link2`, which
/// tests `state == 2` and falls to `default`. `case1` loops back to `head`;
/// `case2` loops back to `head` only when `loop_back_c2` is set.
/// Returns the function and the blocks in the order
/// `(head, case1, case2, default)`.
fn two_link_dispatcher(loop_back_c2: bool) -> (Funcdata, [BlockId; 4]) {
    let mut fd = build_fd();
    let entry = mk_block(&mut fd);
    let head = mk_block(&mut fd);
    let link2 = mk_block(&mut fd);
    let case1 = mk_block(&mut fd);
    let case2 = mk_block(&mut fd);
    let default = mk_block(&mut fd);

    let ram = ram_space(&fd);
    let state = {
        let vn = fd.new_varnode(4, &Address::new(ram, 0x2000), None);
        fd.vbank_mut()
            .set_input(vn, &mut |_: &mut crate::varnode::VarnodeBank,
                                 _: VarnodeId,
                                 _: VarnodeId| {
                Ok(())
            })
            .unwrap()
    };

    fd.bblocks_mut().add_edge(entry, head);

    compare_tail(&mut fd, head, state, 1, true, 0x1000);
    fd.bblocks_mut().add_edge(head, link2);
    fd.bblocks_mut().add_edge(head, case1);

    compare_tail(&mut fd, link2, state, 2, true, 0x1100);
    fd.bblocks_mut().add_edge(link2, default);
    fd.bblocks_mut().add_edge(link2, case2);

    fd.bblocks_mut().add_edge(case1, head);
    if loop_back_c2 {
        fd.bblocks_mut().add_edge(case2, head);
    } else {
        fd.bblocks_mut().add_edge(case2, default);
    }

    (fd, [head, case1, case2, default])
}

#[test]
fn two_link_chain_maps_each_state_value_to_its_case() {
    let (fd, [head, case1, case2, default]) = two_link_dispatcher(true);

    let got = detect_flattened_dispatch(&fd).expect("a flattened dispatcher");

    assert_eq!(got.dispatcher, head);
    assert_eq!(got.default, default);
    assert_eq!(got.state_to_case.len(), 2);
    assert_eq!(got.state_to_case.get(&1_u64), Some(&case1));
    assert_eq!(got.state_to_case.get(&2_u64), Some(&case2));
}

#[test]
fn case_that_does_not_loop_back_is_rejected() {
    let (fd, _) = two_link_dispatcher(false);

    assert!(detect_flattened_dispatch(&fd).is_none());
}
