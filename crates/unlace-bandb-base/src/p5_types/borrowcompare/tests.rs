use super::*;

const M: uintb = 0xffff_ffff;

fn ids() -> Vec<VarnodeId> {
    let mut map: slotmap::SlotMap<VarnodeId, ()> = slotmap::SlotMap::with_key();
    (0..10).map(|_| map.insert(())).collect()
}
fn v(n: usize) -> Lin {
    Lin::leaf(Leaf::Vn(ids()[n]))
}
fn atom(signed_borrow: bool, signed: bool, p: Lin, q: Lin, neg: bool) -> Atom {
    Atom {
        signed_borrow,
        signed,
        p,
        q,
        neg,
    }
}

#[test]
fn signed_borrow_xor_tree_is_a_signed_compare() {
    let (xh, yh) = (v(1), v(2));
    let c = Lin::leaf(Leaf::Borrow);
    let d = xh.sub(&yh, M);
    let atoms = [
        atom(true, true, xh.clone(), yh.clone(), false),
        atom(true, true, d.clone(), c.clone(), false),
        atom(false, true, d.sub(&c, M), Lin::konst(0, M), false),
    ];
    assert_eq!(signed_match(&atoms, &xh, &yh, M), Some(false));
    let folded = [atom(false, true, d.clone(), c.clone(), true)];
    assert_eq!(signed_match(&folded, &xh, &Lin::konst(0, M), M), None);
    let zero = Lin::konst(0, M);
    let against_zero = [atom(false, true, xh.clone(), c.clone(), true)];
    assert_eq!(signed_match(&against_zero, &xh, &zero, M), Some(true));
    let extra = [
        atoms[0].clone(),
        atoms[1].clone(),
        atom(false, true, xh.clone(), zero, false),
    ];
    assert_eq!(signed_match(&extra, &xh, &yh, M), None);
}

#[test]
fn unsigned_borrow_and_carry_out() {
    let (xh, yh) = (v(1), v(2));
    let c = Lin::leaf(Leaf::Borrow);
    let d = xh.sub(&yh, M);
    let borrow = [
        atom(false, false, xh.clone(), yh.clone(), false),
        atom(false, false, d.clone(), c.clone(), false),
    ];
    assert_eq!(unsigned_match(&borrow, false, &xh, &yh, M), Some(false));
    let notc = Lin::konst(1, M).sub(&c, M);
    let carry = [
        atom(false, false, yh.clone(), xh.clone(), false),
        atom(false, false, d.clone(), notc, false),
    ];
    assert_eq!(unsigned_match(&carry, false, &xh, &yh, M), Some(true));
    let wrong = [
        atom(false, false, xh.clone(), yh.clone(), false),
        atom(false, false, d, Lin::konst(1, M), false),
    ];
    assert_eq!(unsigned_match(&wrong, false, &xh, &yh, M), None);
}

#[test]
fn carried_into_needs_the_carry_and_the_high_word_in_one_sum() {
    let c = Lin::leaf(Leaf::Borrow);
    let hi = ids()[7];
    let sum = v(7).add(&v(8), M).add(&c, M);
    assert!(carried_into(&[sum], hi, M));
    let apart = [v(7).add(&v(8), M), v(9).add(&c, M)];
    assert!(!carried_into(&apart, hi, M));
}

mod inputs {
    use std::rc::Rc;

    use unlace_base::address::Address;
    use unlace_base::space::{
        AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
    };

    use super::super::*;
    use crate::context::ArchContext;

    fn fd() -> Funcdata {
        let mut m = AddrSpaceManager::new();
        m.insert_space(Rc::new(ConstantSpace::new())).unwrap();
        m.insert_space(Rc::new(UniqueSpace::new(1, 0, false)))
            .unwrap();
        let ram = Rc::new(AddrSpace::new(
            spacetype::IPTR_PROCESSOR,
            "ram",
            false,
            4,
            1,
            2,
            addrspace_flags::hasphysical,
            1,
            1,
        ));
        m.insert_space(Rc::clone(&ram)).unwrap();
        Funcdata::new(
            "f",
            "f",
            Rc::new(ArchContext::new(m)),
            Address::new(ram, 0x1000),
            0x1000_0000,
            0x40,
        )
        .unwrap()
    }

    fn at(fd: &Funcdata, off: u64) -> Address {
        Address::new(
            Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap()),
            off,
        )
    }

    fn input(fd: &mut Funcdata, off: u64, size: int4) -> VarnodeId {
        let a = at(fd, off);
        let vn = fd.new_varnode(size, &a, None);
        fd.set_input_varnode(vn).unwrap()
    }

    fn op(fd: &mut Funcdata, code: OpCode, inputs: &[VarnodeId], out: Option<(u64, int4)>) -> OpId {
        let pc = at(fd, 0x2000);
        let op = fd.new_op(inputs.len() as int4, pc);
        fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        match out {
            Some((0, size)) => {
                fd.new_unique_out(size, op).unwrap();
            }
            Some((off, size)) => {
                let a = at(fd, off);
                fd.new_varnode_out(size, &a, op).unwrap();
            }
            None => {}
        }
        op
    }

    #[test]
    fn a_wider_write_from_below_covers_the_pair() {
        let mut fd = fd();
        let k = fd.new_constant(8, 0);
        op(&mut fd, OpCode::CPUI_COPY, &[k], Some((0x3c, 8)));
        assert!(written_over(&fd, &at(&fd, 0x40), 8));
        assert!(!written_over(&fd, &at(&fd, 0x44), 8));
    }

    #[test]
    fn a_consumed_word_is_not_joined_again() {
        let mut fd = fd();
        let lo = input(&mut fd, 0x40, 4);
        let hi = input(&mut fd, 0x44, 4);
        assert!(join(&mut fd, lo, hi));
        assert!(!join(&mut fd, lo, hi));
    }

    #[test]
    fn only_an_or_tested_against_zero_is_an_equality() {
        let mut fd = fd();
        let (a, b) = (input(&mut fd, 0x40, 4), input(&mut fd, 0x44, 4));
        let or = op(&mut fd, OpCode::CPUI_INT_OR, &[a, b], Some((0, 4)));
        assert!(!compared_with_zero(&fd, or));
        let out = fd.obank().get(or).unwrap().get_out().unwrap();
        let zero = fd.new_constant(4, 0);
        op(&mut fd, OpCode::CPUI_INT_EQUAL, &[out, zero], Some((0, 1)));
        assert!(compared_with_zero(&fd, or));
    }
}
