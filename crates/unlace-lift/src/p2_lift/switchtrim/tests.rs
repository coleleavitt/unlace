use std::rc::Rc;

use unlace_base::space::{AddrSpace, addrspace_flags, spacetype};

use super::*;

fn space(index: i32, name: &str) -> Rc<AddrSpace> {
    Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        name,
        false,
        2,
        1,
        index,
        addrspace_flags::hasphysical,
        1,
        1,
    ))
}

#[test]
fn offsets_in_different_spaces_never_overlap() {
    let (code, data) = (space(2, "code"), space(3, "data"));
    let target = Address::new(Rc::clone(&code), 0x100);
    assert!(same_space(&target, &Address::new(code, 0x100)));
    assert!(!same_space(&target, &Address::new(data, 0x100)));
}
