//! Tests for helper roles and `RuleStrcpyChain`.

use std::rc::Rc;

use crate::action::Rule;
use crate::context::{ArchContext, BlockId};
use crate::fspec::FuncCallSpecs;
use crate::funcdata_spacebase::spacebase_fixtures::{build_fd, reg_addr};

use super::*;

#[test]
fn fortified_variants_are_named() {
    assert!(is_fortified_name("__memcpy_chk"));
    assert!(is_fortified_name("j___strcpy_chk@GLIBC_2.3.4"));
    assert!(!is_fortified_name("memcpy"));
    assert_eq!(role_of_name("__memcpy_chk"), Some(HelperRole::Memcpy));
}

#[test]
fn builtin_memcmp_has_its_role() {
    assert_eq!(
        role_of_builtin(userop::BUILTIN_MEMCMP),
        Some(HelperRole::Memcmp)
    );
}

struct Fx {
    fd: Funcdata,
    block: BlockId,
    pc: u64,
}

impl Fx {
    fn new() -> Self {
        let original = build_fd();
        let entry = original.get_address().clone();
        let manager = Rc::clone(&original.get_arch().manage);
        drop(original);
        let mut context = ArchContext::new_shared(manager);
        context.unlace_options.set(HelperRoles(true));
        let mut fd = Funcdata::new("f", "f", Rc::new(context), entry, 0x1000_0000, 0x40).unwrap();
        let root = fd.bblocks_root_pub();
        let block = fd.bblocks_mut().new_block_basic(root);
        Fx {
            fd,
            block,
            pc: 0x1100,
        }
    }

    fn input(&mut self, off: u64) -> VarnodeId {
        let vn = self.fd.new_varnode(8, &reg_addr(&self.fd, off), None);
        self.fd.set_input_varnode(vn).unwrap()
    }

    fn op(&mut self, code: OpCode, inputs: &[VarnodeId], out: bool) -> (OpId, Option<VarnodeId>) {
        self.pc += 4;
        let op = self
            .fd
            .new_op(inputs.len() as int4, reg_addr(&self.fd, self.pc));
        self.fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            self.fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        let out = out.then(|| self.fd.new_unique_out(8, op).unwrap());
        self.fd.op_insert(op, self.block, None);
        (op, out)
    }

    fn call(&mut self, name: &str, args: &[VarnodeId], out: bool) -> (OpId, Option<VarnodeId>) {
        let entry = 0x2000 + 0x100 * self.fd.num_calls() as u64;
        let target = self.fd.new_constant(8, entry);
        let mut inputs = vec![target];
        inputs.extend_from_slice(args);
        let (op, out) = self.op(OpCode::CPUI_CALL, &inputs, out);
        let at = reg_addr(&self.fd, entry);
        let mut fc = FuncCallSpecs::new(op, at.clone());
        fc.set_funcdata(at, name).unwrap();
        self.fd.push_call_specs(fc);
        (op, out)
    }
}

/// `len = strlen(s); write(fd, s, len); memcpy(d, s, len + 1)`.
fn chain(memcpy: &str) -> (Fx, OpId, OpId) {
    let mut fx = Fx::new();
    let (d, s, fdes) = (fx.input(0x40), fx.input(0x48), fx.input(0x50));
    let len = fx.call("strlen", &[s], true).1.unwrap();
    let (write, _) = fx.call("write", &[fdes, s, len], true);
    let one = fx.fd.new_constant(8, 1);
    let n = fx.op(OpCode::CPUI_INT_ADD, &[len, one], true).1.unwrap();
    let (copy, _) = fx.call(memcpy, &[d, s, n], false);
    (fx, copy, write)
}

#[test]
fn the_chain_keeps_a_call_that_reads_the_length() {
    let (mut fx, copy, write) = chain("memcpy");
    assert_eq!(RuleStrcpyChain::new("g").apply_op(copy, &mut fx.fd), 1);
    let w = fx.fd.obank().get(write).unwrap();
    assert!(!w.is_dead());
    assert_eq!(w.code(), OpCode::CPUI_CALL);
}

#[test]
fn a_fortified_copy_is_not_a_strcpy() {
    let (mut fx, copy, _) = chain("__memcpy_chk");
    assert_eq!(RuleStrcpyChain::new("g").apply_op(copy, &mut fx.fd), 0);
}
