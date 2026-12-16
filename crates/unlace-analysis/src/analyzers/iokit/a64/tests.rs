use super::*;

/// `ldp x0, x1, [x2], #16` and `ldp x0, x1, [x2, #16]!` write x2 back.
#[test]
fn a_writeback_pair_load_forgets_its_base() {
    for ins in [0xa8c1_0440u32, 0xa9c1_0440] {
        let mut regs = Regs::default();
        regs.set(2, Some(0x1000));
        clobber_generic(ins, &mut regs);
        assert_eq!(regs.get(2), None, "{ins:#x}");
    }
    let mut regs = Regs::default();
    regs.set(2, Some(0x1000));
    clobber_generic(0xa941_0440, &mut regs);
    assert_eq!(regs.get(2), Some(0x1000));
}
