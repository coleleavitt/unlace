//! Tests for `ActionSwiftError`'s return side: the error a throwing function hands back,
//! its own or one a callee left, reaches `swift_throw`.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};

use super::*;
use crate::context::{ArchContext, BlockId};
use crate::fspec::{FuncCallSpecs, ProtoModel};
use crate::swiftcall::{
    SWIFTASYNCCALL, SWIFTASYNCCALL_THROWS, SWIFTCALL, SWIFTCALL_THROWS, SwiftAbi,
};
use crate::userop::BUILTIN_SWIFT_THROW;

const ERR: u64 = 0x100;

fn manager() -> AddrSpaceManager {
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
    m
}

fn model(m: &AddrSpaceManager, name: &str) -> Rc<ProtoModel> {
    let mut p = ProtoModel::new(m);
    p.set_name(name);
    Rc::new(p)
}

struct Fx {
    fd: Funcdata,
    block: BlockId,
    pc: u64,
    plain: Rc<ProtoModel>,
    throws: Rc<ProtoModel>,
}

impl Fx {
    fn new() -> Self {
        let m = manager();
        let ram = Rc::clone(m.get_space_by_name("ram").unwrap());
        let at = |off| Address::new(Rc::clone(&ram), off);
        let plain = model(&m, SWIFTCALL);
        let throws = model(&m, SWIFTCALL_THROWS);
        let abi = SwiftAbi {
            self_reg: (at(0x108), 8),
            error_reg: (at(ERR), 8),
            async_reg: (at(0x110), 8),
            async_names: BTreeMap::new(),
            async_context: None,
            throws: Rc::clone(&throws),
            plain: Rc::clone(&plain),
            asynccall: model(&m, SWIFTASYNCCALL),
            asynccall_throws: model(&m, SWIFTASYNCCALL_THROWS),
            maybe_self: BTreeSet::new(),
            no_self: BTreeSet::new(),
        };
        let mut context = ArchContext::new(m);
        context.unlace_states.set(Rc::new(abi));
        let mut fd =
            Funcdata::new("f", "f", Rc::new(context), at(0x1000), 0x1000_0000, 0x40).unwrap();
        fd.get_func_proto_mut().set_model(Some(Rc::clone(&throws)));
        let root = fd.bblocks_root_pub();
        let block = fd.bblocks_mut().new_block_basic(root);
        Fx {
            fd,
            block,
            pc: 0x1000,
            plain,
            throws,
        }
    }

    fn at(&self, off: u64) -> Address {
        Address::new(
            Rc::clone(
                self.fd
                    .get_arch()
                    .manage()
                    .get_space_by_name("ram")
                    .unwrap(),
            ),
            off,
        )
    }

    fn emit(&mut self, code: OpCode, inputs: &[crate::context::VarnodeId]) -> OpId {
        self.pc += 4;
        let op = self.fd.new_op(inputs.len() as int4, self.at(self.pc));
        self.fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            self.fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        self.fd.op_insert(op, self.block, None);
        op
    }

    fn call(&mut self, model: &Rc<ProtoModel>) {
        let target = self.fd.new_constant(8, 0x2000);
        let op = self.emit(OpCode::CPUI_CALL, &[target]);
        let mut fc = FuncCallSpecs::new(op, self.at(0x2000));
        fc.proto_mut().set_model(Some(Rc::clone(model)));
        self.fd.push_call_specs(fc);
    }

    fn ret(&mut self) {
        let zero = self.fd.new_constant(8, 0);
        self.emit(OpCode::CPUI_RETURN, &[zero]);
    }

    fn throws_at_return(&self) -> bool {
        self.fd.obank().iter_alive().any(|op| {
            let o = self.fd.obank().get(op).unwrap();
            o.code() == OpCode::CPUI_CALLOTHER
                && o.get_in(0)
                    .and_then(|v| self.fd.vbank().get(v))
                    .is_some_and(|v| v.get_offset() == BUILTIN_SWIFT_THROW as u64)
        })
    }
}

#[test]
fn a_forwarded_callee_error_is_thrown_at_the_return() {
    let mut fx = Fx::new();
    let throws = Rc::clone(&fx.throws);
    fx.call(&throws);
    fx.ret();
    apply_swift_error(&mut fx.fd);
    assert!(fx.throws_at_return());
}

#[test]
fn a_non_throwing_call_before_the_return_keeps_the_error() {
    let mut fx = Fx::new();
    let err = fx.fd.new_constant(8, 0x5000);
    let out = fx.emit(OpCode::CPUI_COPY, &[err]);
    let at = fx.at(ERR);
    fx.fd.new_varnode_out(8, &at, out).unwrap();
    let plain = Rc::clone(&fx.plain);
    fx.call(&plain);
    fx.ret();
    apply_swift_error(&mut fx.fd);
    assert!(fx.throws_at_return());
}

#[test]
fn a_function_that_does_not_throw_gets_no_throw() {
    let mut fx = Fx::new();
    let plain = Rc::clone(&fx.plain);
    fx.fd.get_func_proto_mut().set_model(Some(plain));
    let throws = Rc::clone(&fx.throws);
    fx.call(&throws);
    fx.ret();
    apply_swift_error(&mut fx.fd);
    assert!(!fx.throws_at_return());
}
