use super::*;
use crate::dtype::{Datatype, type_class, type_metatype};
use crate::fspec::{FuncProto, ParamEntry, ProtoModel};
use std::rc::Rc;
use unlace_base::address::Address;
use unlace_base::space::{
    AddrSpace, AddrSpaceManager, ConstantSpace, JoinSpace, RegisterLookup, VarnodeStorage,
    spacetype,
};

struct Registers;
impl RegisterLookup for Registers {
    fn get_register(&self, _: &str) -> UnlaceResult<VarnodeStorage> {
        Err(unlace_base::error::UnlaceError::lowlevel(
            "name lookup unused",
        ))
    }
    fn get_register_name(&self, space: &Rc<AddrSpace>, off: u64, size: i32) -> String {
        self.get_exact_register_name(space, off, size)
    }
    fn get_exact_register_name(&self, _: &Rc<AddrSpace>, off: u64, size: i32) -> String {
        if (off == 0x20 && size == 8) || ([0x20, 0x24].contains(&off) && size == 4) {
            "register".to_string()
        } else {
            String::new()
        }
    }
}

fn sample(
    big: bool,
    truncated: bool,
    slots: &[(u64, type_class)],
) -> (AddrSpaceManager, FuncProto, Address) {
    sample_with_outputs(big, truncated, slots, &[])
}

/// [`sample`] whose model also returns in `outputs`.
fn sample_with_outputs(
    big: bool,
    truncated: bool,
    slots: &[(u64, type_class)],
    outputs: &[(u64, type_class)],
) -> (AddrSpaceManager, FuncProto, Address) {
    sample_full(big, truncated, slots, outputs, None)
}

/// [`sample_with_outputs`] whose input list also has a `joined` entry of the
/// register's two words.
fn sample_full(
    big: bool,
    truncated: bool,
    slots: &[(u64, type_class)],
    outputs: &[(u64, type_class)],
    joined: Option<type_class>,
) -> (AddrSpaceManager, FuncProto, Address) {
    let mut manager = AddrSpaceManager::new();
    manager.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    let ram = Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "ram",
        big,
        8,
        1,
        1,
        0,
        0,
        0,
    ));
    if truncated {
        ram.truncate_space(4);
    }
    manager.insert_space(ram).unwrap();
    manager.set_default_code_space(1).unwrap();
    manager.set_default_data_space(1).unwrap();
    let register = Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "register",
        big,
        4,
        1,
        2,
        0,
        0,
        0,
    ));
    manager.insert_space(register.clone()).unwrap();
    manager
        .insert_space(Rc::new(JoinSpace::new(3, false)))
        .unwrap();
    manager.set_register_lookup(Rc::new(Registers));
    let mut model = ProtoModel::new(&manager);
    model.build_param_list("standard").unwrap();
    for (group, &(offset, class)) in slots.iter().enumerate() {
        let entry = ParamEntry::seed(
            group as int4,
            class,
            register.clone(),
            offset,
            4,
            1,
            0,
            0,
            true,
            false,
            model.input().get_entry(),
            &manager,
        )
        .unwrap();
        model.input_mut().push_entry(entry);
    }
    if let Some(class) = joined {
        let word = |offset: u64| VarnodeStorage {
            space: Some(register.clone()),
            offset,
            size: 4,
        };
        let record = manager.find_add_join(&[word(0x24), word(0x20)], 0).unwrap();
        let unified = record.get_unified();
        let entry = ParamEntry::seed(
            slots.len() as int4,
            class,
            Rc::clone(unified.space.as_ref().unwrap()),
            unified.offset,
            8,
            1,
            0,
            0,
            true,
            false,
            model.input().get_entry(),
            &manager,
        )
        .unwrap();
        model.input_mut().push_entry(entry);
    }
    model.input_mut().finish_decode();
    for (group, &(offset, class)) in outputs.iter().enumerate() {
        let entry = ParamEntry::seed(
            group as int4,
            class,
            register.clone(),
            offset,
            4,
            1,
            0,
            0,
            true,
            false,
            model.output().get_entry(),
            &manager,
        )
        .unwrap();
        model.output_mut().push_entry(entry);
    }
    model.output_mut().finish_decode();
    let mut proto = FuncProto::new();
    proto.set_internal(
        Rc::new(model),
        Rc::new(Datatype::new(0, type_metatype::TYPE_VOID)),
    );
    (manager, proto, Address::new(register, 0x20))
}

#[test]
fn auto_excludes_high_words_and_multiple_slots() {
    use type_class::TYPECLASS_GENERAL as GENERAL;
    for big in [false, true] {
        let low = if big { 0x24 } else { 0x20 };
        let high = if big { 0x20 } else { 0x24 };
        for (slots, expected) in [
            (vec![(low, GENERAL)], true),
            (vec![(high, GENERAL)], false),
            (vec![(low, GENERAL), (high, GENERAL)], false),
        ] {
            let (manager, proto, addr) = sample(big, true, &slots);
            assert_eq!(auto_register(&manager, &proto, &addr, 8, false), expected);
            assert!(!auto_register(&manager, &proto, &addr, 16, false));
            assert!(!auto_register(&manager, &proto, &(&addr + 8), 8, false));
            let memory = Address::new(manager.get_default_data_space().unwrap().clone(), 0x20);
            assert!(!auto_register(&manager, &proto, &memory, 8, false));
            let (manager, proto, addr) = sample(big, false, &slots);
            assert!(!auto_register(&manager, &proto, &addr, 8, false));
        }
    }
}

/// The input side of a float slot at the low end of a wider named register is
/// guarded on every target (#1834: x86-64 `movq %rdi,%xmm0` before a call);
/// a high-end slot, two slots and the output side are not.
#[test]
fn auto_registers_a_low_float_input_slot_on_any_target() {
    use type_class::{TYPECLASS_FLOAT as FLOAT, TYPECLASS_GENERAL as GENERAL};
    for big in [false, true] {
        let low = if big { 0x24 } else { 0x20 };
        let high = if big { 0x20 } else { 0x24 };
        for truncated in [false, true] {
            let (manager, proto, addr) = sample(big, truncated, &[(low, FLOAT)]);
            assert!(auto_register(&manager, &proto, &addr, 8, false));
            assert!(!auto_register(&manager, &proto, &addr, 8, true));
            let (manager, proto, addr) =
                sample_with_outputs(big, truncated, &[(low, FLOAT)], &[(low, FLOAT)]);
            assert!(auto_register(&manager, &proto, &addr, 8, false));
            assert!(!auto_register(&manager, &proto, &addr, 8, true));
            let (manager, proto, addr) =
                sample_with_outputs(big, true, &[(low, GENERAL)], &[(low, GENERAL)]);
            assert!(auto_register(&manager, &proto, &addr, 8, true));
            assert!(!auto_register(&manager, &proto, &(&addr + 8), 8, false));
            let memory = Address::new(manager.get_default_data_space().unwrap().clone(), 0x20);
            assert!(!auto_register(&manager, &proto, &memory, 8, false));
            for slots in [
                vec![(high, FLOAT)],
                vec![(low, FLOAT), (high, FLOAT)],
                vec![(low, FLOAT), (high, GENERAL)],
            ] {
                let (manager, proto, addr) = sample(big, truncated, &slots);
                assert!(!auto_register(&manager, &proto, &addr, 8, false));
            }
        }
    }
}

#[test]
fn levels_are_ordered_so_the_gate_can_use_a_threshold() {
    // Both guards read `level >= LEVEL_IN` / `level >= LEVEL_FULL`, and
    // `auto` enables a subset of `in`, so the vocabulary must stay monotone.
    const _: () = assert!(LEVEL_OFF < LEVEL_AUTO);
    const _: () = assert!(LEVEL_AUTO < LEVEL_IN);
    const _: () = assert!(LEVEL_IN < LEVEL_FULL);
}

#[test]
fn apply_parses_the_four_modes() {
    assert_eq!(OptionCallOverlap.apply("auto").expect("auto").0, LEVEL_AUTO);
    assert_eq!(OptionCallOverlap.apply("off").expect("off").0, LEVEL_OFF);
    assert_eq!(OptionCallOverlap.apply("in").expect("in").0, LEVEL_IN);
    assert_eq!(OptionCallOverlap.apply("full").expect("full").0, LEVEL_FULL);
    // `on` and the empty parameter are the full guard.
    assert_eq!(OptionCallOverlap.apply("on").expect("on").0, LEVEL_FULL);
    assert_eq!(OptionCallOverlap.apply("").expect("empty").0, LEVEL_FULL);
    assert!(OptionCallOverlap.apply("wide").is_err());
}

/// A `join` entry over the register's two words lives in the join space, where
/// `contained_by` does not see it: the low float slot is then not the
/// register's one slot, and no trial is guarded.
#[test]
fn auto_refuses_a_float_slot_a_join_entry_overlaps() {
    use type_class::TYPECLASS_FLOAT as FLOAT;
    let (manager, proto, addr) = sample_full(false, false, &[(0x20, FLOAT)], &[], None);
    assert!(auto_register(&manager, &proto, &addr, 8, false));
    let (manager, proto, addr) = sample_full(false, false, &[(0x20, FLOAT)], &[], Some(FLOAT));
    assert!(!auto_register(&manager, &proto, &addr, 8, false));
}
