//! Tests for the error-register evidence of `swiftinfer`: which reads after a call are a
//! test of `swifterror`, and the model the evidence picks.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use unlace_base::types::int4;
use unlace_num::opcodes::OpCode;

use super::*;
use crate::context::{ArchContext, BlockId};
use crate::fspec::FuncCallSpecs;
use crate::funcdata_spacebase::spacebase_fixtures::{build_fd, reg_addr};
use crate::swiftcall::{
    SWIFTASYNCCALL, SWIFTASYNCCALL_THROWS, SWIFTCALL, SWIFTCALL_THROWS, SwiftAbi,
};

const ERR: u64 = 0x100;

fn model(manager: &unlace_base::space::AddrSpaceManager, name: &str) -> Rc<ProtoModel> {
    let mut m = ProtoModel::new(manager);
    m.set_name(name);
    Rc::new(m)
}

struct Fx {
    fd: Funcdata,
    pc: u64,
    err: VarnodeId,
}

impl Fx {
    fn new() -> Self {
        let original = build_fd();
        let entry = original.get_address().clone();
        let manager = Rc::clone(&original.get_arch().manage);
        let reg = |off| reg_addr(&original, off);
        let abi = SwiftAbi {
            self_reg: (reg(0x108), 8),
            error_reg: (reg(ERR), 8),
            async_reg: (reg(0x110), 8),
            async_names: BTreeMap::new(),
            async_context: None,
            throws: model(&manager, SWIFTCALL_THROWS),
            plain: model(&manager, SWIFTCALL),
            asynccall: model(&manager, SWIFTASYNCCALL),
            asynccall_throws: model(&manager, SWIFTASYNCCALL_THROWS),
            maybe_self: BTreeSet::new(),
            no_self: BTreeSet::new(),
        };
        drop(original);
        let mut context = ArchContext::new_shared(manager);
        context.unlace_states.set(Rc::new(abi));
        let mut fd =
            Funcdata::new("func", "func", Rc::new(context), entry, 0x1000_0000, 0x40).unwrap();
        let err = fd.new_varnode(8, &reg_addr(&fd, ERR), None);
        let err = fd.set_input_varnode(err).unwrap();
        Fx {
            fd,
            pc: 0x1100,
            err,
        }
    }

    fn block(&mut self) -> BlockId {
        let root = self.fd.bblocks_root_pub();
        self.fd.bblocks_mut().new_block_basic(root)
    }

    fn emit(&mut self, bl: BlockId, code: OpCode, inputs: &[VarnodeId], out: int4) -> OpId {
        self.pc += 4;
        let op = self
            .fd
            .new_op(inputs.len() as int4, reg_addr(&self.fd, self.pc));
        self.fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            self.fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        if out > 0 {
            self.fd.new_unique_out(out, op).unwrap();
        }
        self.fd.op_insert(op, bl, None);
        op
    }

    fn call(&mut self, bl: BlockId, name: &str) -> OpId {
        let target = self.fd.new_constant(8, 0x2000);
        let op = self.emit(bl, OpCode::CPUI_CALL, &[target], 0);
        let entry = reg_addr(&self.fd, 0x2000);
        let mut fc = FuncCallSpecs::new(op, entry.clone());
        if !name.is_empty() {
            fc.set_funcdata(entry, name).unwrap();
        }
        self.fd.push_call_specs(fc);
        op
    }

    fn out(&self, op: OpId) -> VarnodeId {
        self.fd.obank().get(op).unwrap().get_out().unwrap()
    }
}

fn throws(fx: &Fx, call: OpId) -> bool {
    error_passing_call(&fx.fd, call).is_some()
}

#[test]
fn a_comparison_of_the_entry_value_is_the_error_test() {
    let mut fx = Fx::new();
    let bl = fx.block();
    let call = fx.call(bl, "");
    let zero = fx.fd.new_constant(8, 0);
    let err = fx.err;
    fx.emit(bl, OpCode::CPUI_INT_NOTEQUAL, &[err, zero], 1);
    assert!(throws(&fx, call));
}

#[test]
fn a_save_through_a_temporary_is_no_error_test() {
    let mut fx = Fx::new();
    let bl = fx.block();
    let call = fx.call(bl, "");
    let err = fx.err;
    let copy = fx.emit(bl, OpCode::CPUI_COPY, &[err], 8);
    let tmp = fx.out(copy);
    let space = fx.fd.new_constant(4, 3);
    let slot = fx.fd.new_constant(8, 0x40);
    fx.emit(bl, OpCode::CPUI_STORE, &[space, slot, tmp], 0);
    assert!(!throws(&fx, call));
}

#[test]
fn arithmetic_on_the_entry_value_is_no_error_test() {
    let mut fx = Fx::new();
    let bl = fx.block();
    let call = fx.call(bl, "");
    let one = fx.fd.new_constant(8, 1);
    let err = fx.err;
    fx.emit(bl, OpCode::CPUI_INT_ADD, &[err, one], 8);
    assert!(!throws(&fx, call));
}

#[test]
fn a_copy_that_is_tested_is_the_error_test() {
    let mut fx = Fx::new();
    let bl = fx.block();
    let call = fx.call(bl, "");
    let err = fx.err;
    let copy = fx.emit(bl, OpCode::CPUI_COPY, &[err], 8);
    let tmp = fx.out(copy);
    let zero = fx.fd.new_constant(8, 0);
    fx.emit(bl, OpCode::CPUI_INT_EQUAL, &[tmp, zero], 1);
    assert!(throws(&fx, call));
}

#[test]
fn a_read_in_the_next_block_is_not_this_calls_test() {
    let mut fx = Fx::new();
    let first = fx.block();
    let second = fx.block();
    fx.fd.bblocks_mut().add_edge(first, second);
    let call = fx.call(first, "");
    let zero = fx.fd.new_constant(8, 0);
    let err = fx.err;
    fx.emit(second, OpCode::CPUI_INT_NOTEQUAL, &[err, zero], 1);
    assert!(!throws(&fx, call));
}

#[test]
fn throwing_evidence_keeps_an_async_callee_async_and_skips_c_names() {
    let mut fx = Fx::new();
    let bl = fx.block();
    fx.call(bl, "");
    fx.call(bl, "free");
    let abi = fx.fd.get_arch().unlace_states.get_rc::<SwiftAbi>().unwrap();
    let t = Rc::clone(&abi.throws);
    let picked = throwing_model(&fx.fd, 0, Some(&abi.asynccall), Rc::clone(&t)).unwrap();
    assert_eq!(picked.get_name(), SWIFTASYNCCALL_THROWS);
    let picked = throwing_model(&fx.fd, 0, None, Rc::clone(&t)).unwrap();
    assert_eq!(picked.get_name(), SWIFTCALL_THROWS);
    let c = model(fx.fd.get_arch().manage(), "__cdecl");
    assert!(throwing_model(&fx.fd, 0, Some(&c), Rc::clone(&t)).is_none());
    assert!(throwing_model(&fx.fd, 1, None, t).is_none());
}

#[test]
fn cxx_names_are_not_swift() {
    for name in ["ns::f()", "Foo::bar(int)", "_ZN2ns1fEv", "__ZN2ns1fEv"] {
        assert!(!may_be_swift_name(name), "{name}");
    }
    for name in ["$s4main3FooV3baryyF", "Foo.bar(x:)", "sub_1000", ""] {
        assert!(may_be_swift_name(name), "{name}");
    }
}

#[test]
fn an_and_whose_result_nothing_tests_is_no_error_test() {
    let mut fx = Fx::new();
    let bl = fx.block();
    let call = fx.call(bl, "");
    let err = fx.err;
    fx.emit(bl, OpCode::CPUI_INT_AND, &[err, err], 8);
    assert!(!throws(&fx, call));
}

#[test]
fn an_and_compared_with_zero_is_the_error_test() {
    let mut fx = Fx::new();
    let bl = fx.block();
    let call = fx.call(bl, "");
    let err = fx.err;
    let and = fx.emit(bl, OpCode::CPUI_INT_AND, &[err, err], 8);
    let tested = fx.out(and);
    let zero = fx.fd.new_constant(8, 0);
    fx.emit(bl, OpCode::CPUI_INT_EQUAL, &[tested, zero], 1);
    assert!(throws(&fx, call));
}
