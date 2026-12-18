use crate::{Database, Load, RegVar, VarLocation};

const ANNOTATED: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../unlace-cli/tests/fixtures/idb/cat-annotated.i64"
);
const IDA7: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../unlace-cli/tests/fixtures/idb/cat.i64"
);

fn annotated() -> Database {
    Database::open(ANNOTATED, Load::default()).expect("the fixture reads")
}

#[test]
fn an_ida9_frame_is_a_record_beside_the_function() {
    let db = annotated();
    assert!(db.errors.is_empty(), "{:?}", db.errors);
    let main = db.functions.iter().find(|f| f.start == 0x401a40).unwrap();
    assert_eq!((main.frame.locals, main.frame.saved), (0x178, 0));
    let frame = main.frame.type_info.as_ref().expect("a frame record");
    assert_eq!(frame.type_bytes.first(), Some(&0x0d));
    assert!(
        frame
            .fields
            .windows(b"saved_ptr".len())
            .any(|w| w == b"saved_ptr")
    );
    assert_eq!(main.frame.entry_offset(0), -0x178);
    let ida7 = Database::open(IDA7, Load::default()).unwrap();
    assert!(ida7.functions.iter().all(|f| f.frame.type_info.is_none()));
}

#[test]
fn register_variables() {
    let db = annotated();
    let main = db.functions.iter().find(|f| f.start == 0x401a40).unwrap();
    assert_eq!(
        main.regvars,
        [RegVar {
            start: 0x401a40,
            end: 0x401a90,
            register: "rbx".into(),
            name: "argv_copy".into(),
            comment: "kept argv".into(),
        }]
    );
}

#[test]
fn named_and_typed_data() {
    let db = annotated();
    let at = |a: u64| db.data.iter().find(|d| d.address == a).unwrap();
    let counter = at(0x60b320);
    assert_eq!(counter.name.as_deref(), Some("g_counter"));
    assert!(counter.user_name);
    assert_eq!(counter.type_info.as_ref().unwrap().type_bytes, [0x27, 0]);
    let table = at(0x60b330);
    assert_eq!(table.name.as_deref(), Some("g_table"));
    assert!(table.type_info.is_some());
    let string = at(0x4089a8);
    assert_eq!(
        (string.name.as_deref(), string.user_name, string.kind),
        (Some("aTrySHelpForMor"), false, "Strlit")
    );
}

#[test]
fn operand_forms() {
    let db = annotated();
    let form = |a: u64| {
        db.operand_forms
            .iter()
            .find(|o| o.address == a && o.operand == 1)
            .map(|o| o.form)
    };
    assert_eq!(form(0x401ad4), Some("dec"));
    assert_eq!(form(0x401add), Some("char"));
    assert_eq!(form(0x401a6f), Some("enum"));
}

#[test]
fn hexrays_user_data() {
    let db = annotated();
    let main = db.functions.iter().find(|f| f.start == 0x401a40).unwrap();
    let hx = &main.hexrays;
    assert_eq!(hx.variables.len(), 1);
    let v = &hx.variables[0];
    assert_eq!(
        (v.name.as_str(), v.comment.as_str(), v.definition),
        ("hx_first", "hx comment on a variable", 0x401a45)
    );
    assert_eq!(v.location, VarLocation::Reg { reg: 120, off: 0 });
    assert_eq!(v.type_bytes, [0x05]);
    assert_eq!(hx.comments.len(), 1);
    assert_eq!(
        (hx.comments[0].address, hx.comments[0].text.as_str()),
        (0x401a6f, "hx user comment")
    );
    assert_eq!(hx.numbers.len(), 1);
    assert_eq!(
        (
            hx.numbers[0].address,
            hx.numbers[0].operand,
            hx.numbers[0].form
        ),
        (0x401ad4, 1, "hex")
    );
    let caller = db.functions.iter().find(|f| f.start == 0x4026c0).unwrap();
    assert_eq!(caller.hexrays.calls.len(), 1);
    assert_eq!(caller.hexrays.calls[0].address, 0x4026dd);
    assert!(
        db.functions
            .iter()
            .filter(|f| f.start != 0x401a40 && f.start != 0x4026c0)
            .all(|f| f.hexrays.is_empty())
    );
}

/// An IDA 7 frame is a structure: its members come out at the frame-record offsets
/// IDA 9.5 shows for the same database (`get_func_frame` on cat.i64's `main`), with
/// their names, sizes and type strings; the return address is special.
#[test]
fn an_ida7_frame_structure_has_its_members() {
    let db = Database::open(IDA7, Load::default()).unwrap();
    let main = db.functions.iter().find(|f| f.start == 0x401a40).unwrap();
    let members = &main.frame.members;
    let at = |offset: u64| {
        members
            .iter()
            .find(|m| m.offset == offset)
            .expect("a member")
    };
    assert_eq!(members.len(), 34);
    assert_eq!(at(0).name.as_deref(), Some("var_178"));
    assert!(at(0).width_only);
    assert_eq!(at(32).name.as_deref(), Some("dest"));
    assert!(!at(32).width_only && !at(32).type_bytes.is_empty());
    assert_eq!(
        (at(88).name.as_deref(), at(88).size),
        (Some("argc"), Some(4))
    );
    assert_eq!(
        (at(176).name.as_deref(), at(176).size),
        (Some("stat_buf"), Some(144))
    );
    assert!(at(376).special && at(376).name.is_none());
    assert_eq!(main.frame.entry_offset(at(88).offset), -0x120);
}
