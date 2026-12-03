//! Tests for re-fusing per-lane p-code.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, spacetype};

use super::*;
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
        0,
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
        0x10000000,
        0x40,
    )
    .unwrap()
}

fn reg(fd: &Funcdata, off: u64) -> Address {
    Address::new(
        Rc::clone(
            fd.get_arch()
                .manage()
                .get_space_by_name("register")
                .unwrap(),
        ),
        off,
    )
}

/// `pavgb xmm0, xmm1` as the x86 spec writes it: sixteen calls of user-op
/// `id`, lane `k` writing byte `k` of `XMM0` (0x1200) from byte `k` of `XMM0`
/// and of `XMM1` (0x1220).
fn per_byte_calls(fd: &mut Funcdata, id: u64) -> Vec<OpId> {
    (0..16u64)
        .map(|k| {
            let at = reg(fd, 0x1000);
            let op = fd.new_op(3, at);
            fd.op_set_opcode(op, TypeOp::new(OpCode::CPUI_CALLOTHER, 0, "callother"));
            let idc = fd.new_constant(4, id);
            let a = fd.new_varnode(1, &reg(fd, 0x1200 + k), None);
            let b = fd.new_varnode(1, &reg(fd, 0x1220 + k), None);
            fd.op_set_input(op, idc, 0).unwrap();
            fd.op_set_input(op, a, 1).unwrap();
            fd.op_set_input(op, b, 2).unwrap();
            fd.new_varnode_out(1, &reg(fd, 0x1200 + k), op).unwrap();
            op
        })
        .collect()
}

fn named(id: u64) -> Option<String> {
    match id {
        7 => Some("pavgb".to_string()),
        8 => Some("psadbw".to_string()),
        _ => None,
    }
}

fn out_size(fd: &Funcdata, op: OpId) -> Option<int4> {
    let o = fd.obank().get(op)?;
    fd.vbank().get(o.get_out()?).map(|v| v.get_size())
}

#[test]
fn a_pavgb_written_byte_by_byte_becomes_one_call_on_the_registers() {
    let mut fd = build_fd();
    let ops = per_byte_calls(&mut fd, 7);
    assert!(fuse_userop_lanes(&mut fd, &ops, &named).unwrap());
    assert_eq!(out_size(&fd, ops[0]), Some(16));
    let o = fd.obank().get(ops[0]).unwrap();
    for slot in [1, 2] {
        let v = fd.vbank().get(o.get_in(slot).unwrap()).unwrap();
        assert_eq!(v.get_size(), 16, "input {slot}");
    }
}

#[test]
fn another_user_op_called_once_per_lane_is_left_alone() {
    for id in [8, 9] {
        let mut fd = build_fd();
        let ops = per_byte_calls(&mut fd, id);
        assert!(!fuse_userop_lanes(&mut fd, &ops, &named).unwrap(), "{id}");
        assert!(ops.iter().all(|&op| out_size(&fd, op) == Some(1)), "{id}");
    }
}
