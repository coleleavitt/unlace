use super::*;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../unlace-cli/tests/fixtures/idb/cat.i64"
);

#[test]
fn reads_the_fixture() {
    let db = Database::open(FIXTURE, Load { memory: true }).expect("the fixture reads");
    assert_eq!(db.info.processor, "metapc");
    assert_eq!(db.info.address_bits, 64);
    assert_eq!(db.info.bitness, 64);
    assert_eq!(db.info.file_format, "Elf");
    assert_eq!(db.info.image_base, Some(0x400000));
    assert_eq!(db.segments.len(), 23);
    assert_eq!(db.functions.len(), 209);
    assert!(db.til.as_deref().is_some_and(|t| t.starts_with(b"IDATIL")));
    let main = db
        .functions
        .iter()
        .find(|f| f.name == "main")
        .expect("main");
    assert!(main.type_info.is_some());
    assert!(
        db.functions
            .iter()
            .any(|f| f.no_return && f.name == ".abort")
    );
    assert!(db.functions.windows(2).all(|p| p[0].start < p[1].start));
    assert!(db.memory.iter().any(|run| run.perms.execute
        && run.start <= main.start
        && main.start < run.start + run.bytes.len() as u64));
    assert!(!db.names.is_empty());
    assert!(!db.comments.is_empty());
    assert!(db.errors.is_empty(), "{:?}", db.errors);
}

/// The fixture's rows as idb-rs's `idb-tools export-sqlite` (3ccdf96) writes them.
#[test]
fn records_match_idb_rs_export() {
    let r = Records::open(FIXTURE).expect("the fixture reads");
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(r.meta.len(), 18);
    assert_eq!(r.segments.len(), 23);
    assert_eq!(r.segment_strings.len(), 20);
    assert_eq!(r.functions.len(), 209);
    assert!(r.chunks.is_empty() && r.regvars.is_empty());
    assert_eq!(r.names.len(), 321);
    assert_eq!(r.comments.len(), 838);
    assert_eq!(r.imports.len(), 71);
    assert_eq!(r.exports.len(), 8);
    assert_eq!(r.heads.len(), 7607);
    assert_eq!(r.strings.len(), 156);
    assert_eq!(r.xrefs.len(), 2490);
    assert_eq!(r.netnodes().count(), 12112);
    assert_eq!(r.netnodes().filter(|n| n.node.is_none()).count(), 807);

    let import = r
        .imports
        .iter()
        .find(|i| i.name == "getenv")
        .expect("getenv");
    assert_eq!(
        (import.module.as_deref(), import.address),
        (Some(""), 0x60bcf0)
    );
    assert_eq!(
        r.exports
            .iter()
            .map(|e| (e.address, e.name.as_str()))
            .take(2)
            .collect::<Vec<_>>(),
        [(0x401598, ".init_proc"), (0x402602, "start")]
    );
    let call = r
        .xrefs
        .iter()
        .find(|x| x.from == 0x4015a8)
        .expect("a call xref");
    assert_eq!(
        (call.to, call.kind, call.type_name, call.is_code, call.user),
        (0x401850, 17, "call_near", true, false)
    );
    let s = &r.strings[0];
    assert_eq!(
        (s.address, s.len, s.width, s.layout, s.text.as_str()),
        (
            0x400238,
            28,
            1,
            "TerminatedChar",
            "/lib64/ld-linux-x86-64.so.2"
        )
    );
    let head = r
        .heads
        .iter()
        .find(|h| h.address == 0x400004)
        .expect("a head");
    assert_eq!(
        (head.size, head.kind, head.data_type),
        (1, "data", Some("Byte"))
    );
    let kinds = |k: &str| r.comments.iter().filter(|c| c.kind == k).count();
    assert_eq!(
        (kinds("regular"), kinds("repeatable"), kinds("anterior")),
        (779, 35, 24)
    );
    let main = r
        .functions
        .iter()
        .find(|f| f.name.as_deref() == Some("main"))
        .expect("main");
    assert!(main.type_info.is_some());
}

#[test]
fn records_of_malformed_input_are_an_error_not_a_panic() {
    let data = std::fs::read(FIXTURE).expect("the fixture");
    for len in [0, 4, 64, 4096, data.len() / 2, data.len() - 1] {
        let _ = Records::from_bytes(&data[..len.min(data.len())]);
    }
    let mut flipped = data.clone();
    for i in (0..flipped.len()).step_by(499) {
        flipped[i] ^= 0xa5;
    }
    let _ = Records::from_bytes(&flipped);
}

#[test]
fn string_text_reads_the_strtype_layout_width_and_byte_order() {
    use crate::records::string_text;
    assert_eq!(
        string_text(b"abc\0junk", 0, false),
        ("TerminatedChar", 1, "abc".to_string())
    );
    assert_eq!(
        string_text(b"\x03abcdef", 0b0100, false),
        ("Pascal1", 1, "abc".to_string())
    );
    assert_eq!(
        string_text(b"h\0i\0\0\0", 1, false),
        ("TerminatedChar", 2, "hi".to_string())
    );
    assert_eq!(
        string_text(b"\0h\0i\0\0", 1, true),
        ("TerminatedChar", 2, "hi".to_string())
    );
    assert_eq!(
        string_text(b"\x02\0h\0i\0z\0", 0b1001, false),
        ("Pascal2", 2, "hi".to_string())
    );
    assert_eq!(
        string_text(b"\x09", 0b0100, false),
        ("Pascal1", 1, String::new())
    );
}

#[test]
fn recognizes_the_magic() {
    assert!(Database::is_database(b"IDA1\0\0"));
    assert!(Database::is_database(b"IDA2"));
    assert!(!Database::is_database(b"\x7fELF"));
    assert!(!Database::is_database(b"ID"));
}

#[test]
fn malformed_input_is_an_error_not_a_panic() {
    let data = std::fs::read(FIXTURE).expect("the fixture");
    for len in [
        0,
        3,
        4,
        6,
        26,
        40,
        64,
        200,
        4096,
        data.len() / 3,
        data.len() / 2,
        data.len() - 1,
    ] {
        let _ = Database::from_bytes(&data[..len.min(data.len())], Load { memory: true });
    }
    let mut flipped = data.clone();
    for i in (0..flipped.len()).step_by(997) {
        flipped[i] ^= 0x5a;
    }
    let _ = Database::from_bytes(&flipped, Load { memory: true });
    assert!(Database::from_bytes(b"IDA2\0\0", Load::default()).is_err());
}
