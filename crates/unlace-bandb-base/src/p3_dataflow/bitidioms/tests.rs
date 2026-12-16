//! Tests for `ActionBitScanLoop`'s proof of a bit-scan loop, built by hand: a head that
//! tests bit `i` of `x` and a body that counts `i` up.

use std::rc::Rc;

use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
};

use super::*;
use crate::context::ArchContext;

struct Fx {
    fd: Funcdata,
    at: Address,
}

impl Fx {
    fn new() -> Self {
        let mut m = AddrSpaceManager::new();
        m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
        m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
            .unwrap();
        let ram = Rc::new(AddrSpace::new(
            spacetype::IPTR_PROCESSOR,
            "ram",
            false,
            8,
            1,
            2,
            addrspace_flags::hasphysical,
            1,
            1,
        ));
        m.insert_space(Rc::clone(&ram)).unwrap();
        let entry = Address::new(Rc::clone(&ram), 0x1000);
        let fd = Funcdata::new(
            "f",
            "f",
            Rc::new(ArchContext::new(m)),
            entry,
            0x1000_0000,
            0x40,
        )
        .unwrap();
        Fx {
            fd,
            at: Address::new(ram, 0x1004),
        }
    }

    fn emit(&mut self, bl: BlockId, code: OpCode, inputs: &[VarnodeId], out: int4) -> VarnodeId {
        let op = self.fd.new_op(inputs.len() as int4, self.at.clone());
        self.fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            self.fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        let res = if out > 0 {
            self.fd.new_unique_out(out, op).unwrap()
        } else {
            inputs[0]
        };
        self.fd.op_insert(op, bl, None);
        res
    }

    fn c(&mut self, size: int4, v: u64) -> VarnodeId {
        self.fd.new_constant(size, v)
    }

    /// `for (i = 0; !(x >> i & 1)[ && x != 0]; i++);` as head and body, the
    /// head's `MULTIEQUAL` taking the entry value first.
    fn scan(&mut self, exits_on_zero: bool) -> BlockId {
        self.scan_from(exits_on_zero, 0)
    }

    fn scan_from(&mut self, exits_on_zero: bool, start: u64) -> BlockId {
        let root = self.fd.bblocks_root_pub();
        let pre = self.fd.bblocks_mut().new_block_basic(root);
        let head = self.fd.bblocks_mut().new_block_basic(root);
        let body = self.fd.bblocks_mut().new_block_basic(root);
        let exit = self.fd.bblocks_mut().new_block_basic(root);
        self.fd.bblocks_mut().add_edge(pre, head);
        self.fd.bblocks_mut().add_edge(body, head);
        self.fd.bblocks_mut().add_edge(head, body);
        self.fd.bblocks_mut().add_edge(head, exit);
        let ram = self.at.get_space().cloned().unwrap();
        let x = self.fd.new_varnode(4, &Address::new(ram, 0x40), None);
        let x = self.fd.set_input_varnode(x).unwrap();
        let zero = self.c(4, start);
        let phi = self.fd.new_op(2, self.at.clone());
        self.fd.op_set_opcode_code(phi, OpCode::CPUI_MULTIEQUAL);
        let i = self.fd.new_unique_out(4, phi).unwrap();
        self.fd.op_set_input(phi, zero, 0).unwrap();
        self.fd.op_insert(phi, head, None);
        let shifted = self.emit(head, OpCode::CPUI_INT_RIGHT, &[x, i], 4);
        let one = self.c(4, 1);
        let bit = self.emit(head, OpCode::CPUI_INT_AND, &[shifted, one], 4);
        let zero = self.c(4, 0);
        let mut cond = self.emit(head, OpCode::CPUI_INT_NOTEQUAL, &[bit, zero], 1);
        if exits_on_zero {
            let zero = self.c(4, 0);
            let none = self.emit(head, OpCode::CPUI_INT_EQUAL, &[x, zero], 1);
            cond = self.emit(head, OpCode::CPUI_BOOL_OR, &[cond, none], 1);
        }
        let dest = self.c(8, 0);
        self.emit(head, OpCode::CPUI_CBRANCH, &[dest, cond], 0);
        let one = self.c(4, 1);
        let next = self.emit(body, OpCode::CPUI_INT_ADD, &[i, one], 4);
        self.fd.op_set_input(phi, next, 1).unwrap();
        head
    }
}

#[test]
fn a_scan_that_never_leaves_on_zero_is_ctz() {
    let mut fx = Fx::new();
    let head = fx.scan(false);
    let scan = match_bitscan(&fx.fd, head).expect("the bsf loop");
    assert_eq!(scan.kind, ScanKind::Trailing);
}

#[test]
fn a_scan_that_leaves_zero_with_another_count_is_not_ctz() {
    let mut fx = Fx::new();
    let head = fx.scan(true);
    assert!(match_bitscan(&fx.fd, head).is_none());
}

#[test]
fn the_builtins_zero_values() {
    assert_eq!(zero_result(ScanKind::Trailing, 4), 32);
    assert_eq!(zero_result(ScanKind::Highest, 4), 63);
}

/// `rotl(x, n)` of `size` bytes in a fresh block, and its result.
fn rotl(fx: &mut Fx, size: int4, n: u64) -> (OpId, VarnodeId) {
    let root = fx.fd.bblocks_root_pub();
    let bl = fx.fd.bblocks_mut().new_block_basic(root);
    let ram = fx.at.get_space().cloned().unwrap();
    let x = fx.fd.new_varnode(size, &Address::new(ram, 0x40), None);
    let x = fx.fd.set_input_varnode(x).unwrap();
    let id = fx.c(4, BUILTIN_ROTL as u64);
    let count = fx.c(4, n);
    let out = fx.emit(bl, OpCode::CPUI_CALLOTHER, &[id, x, count], size);
    let op = fx.fd.vbank().get(out).unwrap().get_def().unwrap();
    (op, out)
}

#[test]
fn a_rotate_anded_with_a_variable_stays_a_rotate() {
    let mut fx = Fx::new();
    let (op, out) = rotl(&mut fx, 4, 8);
    let bl = fx.fd.obank().get(op).unwrap().get_parent().unwrap();
    let ram = fx.at.get_space().cloned().unwrap();
    let y = fx.fd.new_varnode(4, &Address::new(ram, 0x48), None);
    let y = fx.fd.set_input_varnode(y).unwrap();
    fx.emit(bl, OpCode::CPUI_INT_AND, &[out, y], 4);
    assert_eq!(RuleBitIdioms::new("g").rotate_to_swap(op, &mut fx.fd), 0);
    assert_eq!(
        fx.fd.obank().get(op).unwrap().code(),
        OpCode::CPUI_CALLOTHER
    );
}

#[test]
fn a_rotate_count_out_of_range_is_left_alone() {
    let mut fx = Fx::new();
    let (op, out) = rotl(&mut fx, 8, 64);
    let bl = fx.fd.obank().get(op).unwrap().get_parent().unwrap();
    let mask = fx.c(8, 0xff);
    fx.emit(bl, OpCode::CPUI_INT_AND, &[out, mask], 8);
    assert_eq!(RuleBitIdioms::new("g").rotate_to_swap(op, &mut fx.fd), 0);
}

#[test]
fn a_seed_constant_is_read_at_the_counters_width() {
    let mut fx = Fx::new();
    let head = fx.scan_from(false, 0x1_0000_0000);
    assert!(match_bitscan(&fx.fd, head).is_some());
}
