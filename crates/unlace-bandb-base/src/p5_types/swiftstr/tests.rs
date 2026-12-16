use super::*;

#[test]
fn small_strings_decode_from_their_two_words() {
    // "shape": count 5, ASCII.
    let lit = decode_small(0x6570616873, 0xe500000000000000).unwrap();
    assert_eq!(lit.bytes, b"shape");
    assert_eq!(lit.payload, None);
    // 15 bytes fill both words.
    let s = b"abcdefghijklmno";
    let w0 = u64::from_le_bytes(s[..8].try_into().unwrap());
    let mut hi = [0u8; 8];
    hi[..7].copy_from_slice(&s[8..15]);
    hi[7] = 0xef;
    let w1 = u64::from_le_bytes(hi);
    assert_eq!(decode_small(w0, w1).unwrap().bytes, s);
    // A non-ASCII string carries the flag off: "é" is two bytes.
    assert_eq!(
        decode_small(0xa9c3, 0xa200000000000000).unwrap().bytes,
        "é".as_bytes()
    );
    // Refused: a count the bytes contradict, the ASCII flag wrong, not UTF-8.
    assert!(decode_small(0x6570616873, 0xe400000000000000).is_none());
    assert!(decode_small(0x6570616873, 0xa500000000000000).is_none());
    assert!(decode_small(0xff, 0xa100000000000000).is_none());
    assert!(small_count(0x80000001038e4750).is_none());
}

#[test]
fn immortal_words_name_their_payload_and_count() {
    assert_eq!(immortal_payload(0x80000001038e4750), Some(0x1038e4770));
    assert_eq!(immortal_payload(0xe500000000000000), None);
    assert_eq!(immortal_count(0xd000000000000028), Some((40, true)));
    assert_eq!(immortal_count(0x1000000000000003), Some((3, false)));
    assert_eq!(immortal_count(0x6570616873), None);
}

#[test]
fn a_confirmed_payload_is_any_utf8() {
    assert!(payload_is_text(b"...", true));
    assert!(payload_is_text(" - ".as_bytes(), true));
    assert!(payload_is_text("\u{1f600}\u{1f600}".as_bytes(), true));
    assert!(!payload_is_text(b"...", false));
    assert!(!payload_is_text(&[0xff, 0xfe, 0x41], true));
}

#[test]
fn a_partner_that_is_no_count_word_rejects_the_object_word() {
    assert_eq!(partner_count(None), Some(None));
    assert_eq!(
        partner_count(Some(0xd000000000000028)),
        Some(Some((40, true)))
    );
    assert_eq!(partner_count(Some(0x1234)), None);
}

mod flow {
    use std::rc::Rc;

    use unlace_base::address::Address;
    use unlace_base::space::{
        AddrSpace, AddrSpaceManager, ConstantSpace, UniqueSpace, addrspace_flags, spacetype,
    };
    use unlace_base::types::int4;
    use unlace_num::opcodes::OpCode;

    use super::super::*;
    use crate::context::{ArchContext, OpId, VarnodeId};

    const OBJECT: u64 = 0x8000_0001_038e_4750;
    const COUNT: u64 = 0xd000_0000_0000_0028;

    fn fd() -> Funcdata {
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

    fn emit(fd: &mut Funcdata, code: OpCode, inputs: &[VarnodeId], out: int4) -> OpId {
        let ram = Rc::clone(fd.get_arch().manage().get_space_by_name("ram").unwrap());
        let op = fd.new_op(inputs.len() as int4, Address::new(ram, 0x1100));
        fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        if out > 0 {
            fd.new_unique_out(out, op).unwrap();
        }
        op
    }

    fn out(fd: &Funcdata, op: OpId) -> VarnodeId {
        fd.obank().get(op).unwrap().get_out().unwrap()
    }

    /// `reg = OBJECT; call(target, COUNT, reg)`, the word in a register.
    fn word_passed_beside_its_count(fd: &mut Funcdata) -> VarnodeId {
        let object = fd.new_constant(8, OBJECT);
        let copy = emit(fd, OpCode::CPUI_COPY, &[object], 8);
        let reg = out(fd, copy);
        let (target, count) = (fd.new_constant(8, 0x2000), fd.new_constant(8, COUNT));
        emit(fd, OpCode::CPUI_CALL, &[target, count, reg], 0);
        reg
    }

    #[test]
    fn a_word_with_only_string_consumers_pairs() {
        let mut fd = fd();
        let reg = word_passed_beside_its_count(&mut fd);
        assert_eq!(flow_partner(&fd, reg, OBJECT), Some(COUNT));
    }

    #[test]
    fn a_word_that_also_feeds_bit_logic_is_left_alone() {
        let mut fd = fd();
        let reg = word_passed_beside_its_count(&mut fd);
        let mask = fd.new_constant(8, 0xff);
        emit(&mut fd, OpCode::CPUI_INT_AND, &[reg, mask], 8);
        assert_eq!(flow_partner(&fd, reg, OBJECT), None);
    }

    #[test]
    fn a_count_compared_through_a_copy_is_found() {
        let mut fd = fd();
        let low = fd.new_unique(8, None);
        let count = fd.new_constant(8, COUNT);
        let copy = emit(&mut fd, OpCode::CPUI_COPY, &[count], 8);
        let copied = out(&fd, copy);
        let eq = emit(&mut fd, OpCode::CPUI_INT_EQUAL, &[low, copied], 1);
        let cond = out(&fd, eq);
        assert_eq!(compared_constant(&fd, cond), Some((low, COUNT)));
    }
}
