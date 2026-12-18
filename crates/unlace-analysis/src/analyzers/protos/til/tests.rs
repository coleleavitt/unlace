//! Tests for the `.til` reader ([`super`]) over hand-built libraries.

use std::io::Write;

use super::{Kind, Til, declare_ida, declare_type_string, frame_members, is_til, to_typelib};

fn dt(v: u16) -> Vec<u8> {
    let v = v + 1;
    if v < 0x80 {
        vec![u8::try_from(v).unwrap()]
    } else {
        vec![
            u8::try_from(v & 0x7f).unwrap() | 0x80,
            u8::try_from(v >> 7).unwrap(),
        ]
    }
}

fn fields(names: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for n in names {
        out.extend(dt(u16::try_from(n.len()).unwrap()));
        out.extend_from_slice(n.as_bytes());
    }
    out
}

fn entry(name: &str, ordinal: u32, tinfo: &[u8], names: &[&str]) -> Vec<u8> {
    assert!(!tinfo.contains(&0), "a type string holds no NUL");
    let mut e = 0x7fff_ffffu32.to_le_bytes().to_vec();
    e.extend_from_slice(name.as_bytes());
    e.push(0);
    e.extend(ordinal.to_le_bytes());
    e.extend_from_slice(tinfo);
    e.push(0);
    e.push(0);
    e.extend(fields(names));
    e.push(0);
    e.push(0);
    e.push(0);
    e
}

fn bucket(entries: &[Vec<u8>], zip: bool) -> Vec<u8> {
    let data: Vec<u8> = entries.concat();
    let mut b = u32::try_from(entries.len()).unwrap().to_le_bytes().to_vec();
    b.extend(u32::try_from(data.len()).unwrap().to_le_bytes());
    if zip {
        let mut enc = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&data).unwrap();
        let packed = enc.finish().unwrap();
        b.extend(u32::try_from(packed.len()).unwrap().to_le_bytes());
        b.extend(packed);
    } else {
        b.extend(data);
    }
    b
}

/// A format-0x12 library: GNU, `int` 4, `bool` 1, `enum` 4, memory model `cm`.
fn library(cm: u8, zip: bool, symbols: &[Vec<u8>], types: &[Vec<u8>]) -> Vec<u8> {
    let mut b = b"IDATIL".to_vec();
    b.extend(0x12u32.to_le_bytes());
    b.extend(u32::from(zip).to_le_bytes());
    b.push(4);
    b.extend_from_slice(b"test");
    b.push(0);
    b.extend([6, cm, 4, 1, 4, 0]);
    b.extend(bucket(symbols, zip));
    b.extend(bucket(types, zip));
    b
}

const INT: u8 = 0x17;
const I32: u8 = 0x14;
const U32: u8 = 0x24;
const CHAR: u8 = 0x32;
const SHORT: u8 = 0x13;

fn types() -> Vec<Vec<u8>> {
    let mut point = vec![0x0d];
    point.extend(dt(2 << 3));
    point.extend([I32, 0x0a, CHAR]);
    let mut flags = vec![0x0d];
    flags.extend(dt(4 << 3));
    flags.extend([0x2e]);
    flags.extend(dt((3 << 1) | 1));
    flags.extend([0x2e]);
    flags.extend(dt((5 << 1) | 1));
    flags.extend([SHORT, 0x1b]);
    flags.extend(dt(6));
    flags.push(CHAR);
    let mut color = vec![0x2d];
    color.extend(dt(3));
    color.extend([0x83, 0x40, 0x41, 0x41]);
    vec![
        entry("pt", 1, &point, &["x", "name"]),
        entry("u32", 2, &[U32], &[]),
        entry("color", 3, &color, &["RED", "GREEN", "BLUE"]),
        entry("flags", 4, &flags, &["a", "b", "s", "buf"]),
    ]
}

fn symbols(cc: u8) -> Vec<Vec<u8>> {
    let mut add = vec![0x0c, cc, INT];
    add.extend(dt(2));
    add.extend([0x0a, 0x3d]);
    add.extend(dt(2));
    add.extend_from_slice(b"pt");
    add.push(INT);
    let mut log = vec![0x0c, 0x40, INT];
    log.extend(dt(1));
    log.extend([0x0a, CHAR | 0x40]);
    let none = vec![0x0c, 0x20, 0x01];
    vec![
        entry("add_pt", 10, &add, &["p", "n"]),
        entry("logf", 11, &log, &["fmt"]),
        entry("tick", 12, &none, &[]),
    ]
}

#[test]
fn a_library_decodes_its_entries() {
    let bytes = library(0x31, false, &symbols(0x30), &types());
    assert!(is_til(&bytes));
    let til = Til::parse(&bytes).unwrap();
    assert_eq!(til.header.title, "test");
    assert_eq!(til.header.ptr_size, 8);
    assert_eq!(til.symbols.len(), 3);
    assert_eq!(til.types.len(), 4);
    let pt = til.types[0].ty.as_ref().unwrap();
    let Kind::Struct(udt) = &pt.kind else {
        panic!("{pt:?}")
    };
    assert_eq!(udt.members.len(), 2);
    assert_eq!(udt.members[1].name.as_deref(), Some("name"));
    let Some(Kind::Func(f)) = til.symbols[0].ty.as_ref().map(|t| &t.kind) else {
        panic!("add_pt is a function")
    };
    assert_eq!(f.args.len(), 2);
    assert_eq!(f.args[0].0.as_deref(), Some("p"));
}

#[test]
fn entries_render_as_library_lines() {
    let bytes = library(0x31, false, &symbols(0x30), &types());
    let text = to_typelib(&bytes, "elf x86_64", 8).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        &lines[..3],
        &["typelib 1", "target elf x86_64", "source til test"]
    );
    for want in [
        "S pt * 16 8",
        " 0 x\tint",
        " 8 name\tchar *",
        "T u32 *\tunsigned int",
        "T color *\tunsigned int",
        "S flags * 12 4",
        " 4 s\tshort",
        " 6 buf\tchar[6]",
        "F add_pt *\tint add_pt(struct pt *p, int n)",
        "F logf *\tint logf(const char *fmt, ...)",
        "F tick *\tvoid tick(void)",
    ] {
        assert!(lines.contains(&want), "missing {want:?} in\n{text}");
    }
    assert!(!text.contains(" a\t"), "a bit-field is a hole:\n{text}");
}

#[test]
fn a_compressed_library_reads_the_same() {
    let plain = library(0x31, false, &symbols(0x30), &types());
    let zipped = library(0x31, true, &symbols(0x30), &types());
    assert_eq!(
        to_typelib(&plain, "t", 8).unwrap(),
        to_typelib(&zipped, "t", 8).unwrap()
    );
}

#[test]
fn a_32_bit_library_keeps_stdcall_and_its_pointer_size() {
    let bytes = library(0x53, false, &symbols(0x50), &types());
    let text = to_typelib(&bytes, "windows x86", 4).unwrap();
    assert!(
        text.contains("F add_pt *\tint __stdcall add_pt(struct pt *p, int n)"),
        "{text}"
    );
    assert!(text.contains("S pt * 8 4"), "{text}");
    assert!(text.contains(" 4 name\tchar *"), "{text}");
}

#[test]
fn malformed_libraries_are_refused_without_panicking() {
    assert!(to_typelib(b"NOTATIL", "t", 8).is_err());
    let bytes = library(0x31, true, &symbols(0x30), &types());
    for cut in 0..bytes.len() {
        let _ = to_typelib(&bytes[..cut], "t", 8);
    }
    let mut bad = bytes.clone();
    bad[6] = 0x20;
    assert!(to_typelib(&bad, "t", 8).is_err());
}

#[test]
fn anonymous_type_names_become_identifiers() {
    assert_eq!(
        super::c_name("$837407842DC9"),
        Some("_837407842DC9".to_string())
    );
    assert_eq!(
        super::c_name("_LARGE_INTEGER::$8374"),
        Some("_LARGE_INTEGER___8374".to_string())
    );
    assert_eq!(super::c_name("pt"), Some("pt".to_string()));
    assert_eq!(super::c_name("int"), None);
    assert_eq!(super::c_name("std::vector<int>"), None);
}

/// `x::y` and `x__y` spell one C name; when the first cannot be laid out the
/// second still defines it.
#[test]
fn an_unrenderable_entry_does_not_take_its_c_name() {
    let mut broken = vec![0x0d];
    broken.extend(dt(1 << 3));
    broken.push(0x3d);
    broken.extend(dt(7));
    broken.extend_from_slice(b"missing");
    let mut point = vec![0x0d];
    point.extend(dt(1 << 3));
    point.push(I32);
    let types = vec![
        entry("x::y", 1, &broken, &["m"]),
        entry("x__y", 2, &point, &["v"]),
    ];
    let bytes = library(0x31, false, &symbols(0x30), &types);
    let text = to_typelib(&bytes, "elf x86_64", 8).unwrap();
    assert!(text.lines().any(|l| l.starts_with("S x__y *")), "{text}");
}

#[test]
fn a_forward_declaration_and_wchar_t_render() {
    let mut forward = vec![0x0d, 0x01];
    forward.extend(dt(7));
    forward.extend_from_slice(b"sqlite3");
    let unnamed = vec![0x0d, 0x01, 0x01];
    let mut uchar = vec![0x3d];
    uchar.extend(dt(7));
    uchar.extend_from_slice(b"wchar_t");
    let mut const_uchar = vec![0x7d];
    const_uchar.extend(dt(7));
    const_uchar.extend_from_slice(b"wchar_t");
    let bytes = library(
        0x31,
        false,
        &[],
        &[
            entry("sqlite3", 1, &forward, &[]),
            entry("UChar", 2, &uchar, &[]),
            entry("UBiDi", 3, &unnamed, &[]),
            entry("CUChar", 4, &const_uchar, &[]),
        ],
    );
    let text = to_typelib(&bytes, "windows x86_64", 8).unwrap();
    assert!(text.contains("T sqlite3 *\tstruct sqlite3"), "{text}");
    assert!(text.contains("T UChar *\twchar_t"), "{text}");
    assert!(text.contains("T CUChar *\tconst wchar_t"), "{text}");
    assert!(text.contains("T UBiDi *\tstruct UBiDi"), "{text}");
    let til = Til::parse(&bytes).unwrap();
    let decls = super::c_declarations(&til, 8);
    assert!(
        decls
            .iter()
            .any(|(_, n, d)| n == "sqlite3" && d == "struct sqlite3;"),
        "{decls:?}"
    );
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn x86_64_registers(reg: u32, size: u64) -> Option<String> {
    Some(
        match (reg, size) {
            (0, 8) => "rax",
            (0, 4) => "eax",
            (1, 8) => "rcx",
            (2, 8) => "rdx",
            (6, 8) => "rsi",
            (7, 8) => "rdi",
            (7, 4) => "edi",
            (8, 8) => "r8",
            (8, 4) => "r8d",
            (21, 1) => "ch",
            _ => return None,
        }
        .to_string(),
    )
}

/// `__usercall` and `__userpurge` prototypes as IDA 9.5 stores them (in
/// `cat-annotated.i64` and a Rust binary's database), spelled with their locations.
#[test]
fn usercall_prototypes_keep_their_locations() {
    let til = Til::parse(&library(0x13, false, &[], &[])).unwrap();
    let cases = [
        (
            "0caf808840f0050104050207ff2148403216",
            "02610262026300",
            "long long __usercall f@<rax>(long long a@<rcx>, int b@<^8>, char c@<ch>)",
        ),
        (
            "0cf00681030306880705ff8301090144ff2150400544",
            "0270027100",
            "__int128 __usercall f@<rdx:rax>(__int128 p@<rsi:rdi>, long long q@<0:r8d, 4:^16.4>)",
        ),
        (
            "0ce007010307080780",
            "0261026200",
            "int __userpurge f@<eax>(int a@<edi>, int b)",
        ),
        (
            "0caf808840f0010306ff8301090148ff215040094807ff214840",
            "0271027300",
            "void __usercall f(__int128 q@<0:r8, 8:^16.8>, int s@<^8>)",
        ),
        (
            "0cf00501030a01080580",
            "056465737400",
            "long long __usercall f@<rax>(void *dest@<rdi>, long long)",
        ),
    ];
    for (ty, fields, want) in cases {
        let got = declare_ida(&til, &hex(ty), &hex(fields), "f", 8, Some(&x86_64_registers))
            .unwrap_or_else(|e| panic!("{want}: {e}"));
        assert_eq!(got.text, want);
        assert!(got.external.is_empty());
    }
    let without = declare_ida(&til, &hex(cases[0].0), &hex(cases[0].1), "f", 8, None);
    assert!(without.is_err());
    assert_eq!(declare_type_string(&til, &hex(cases[0].0), &[], "f", 8), None);
}

#[test]
fn an_undefined_type_is_spelled_by_name_and_reported() {
    let til = Til::parse(&library(0x13, false, &[], &[])).unwrap();
    // size_t f(FILE *fp)
    let ty = [&[0x0c, 0x13][..], &[0x3d, 0x07], b"size_t", &[0x02], &[0x0a, 0x3d, 0x05], b"FILE"]
        .concat();
    let got = declare_ida(&til, &ty, &fields(&["fp"]), "f", 8, None).unwrap();
    assert_eq!(got.text, "size_t f(FILE *fp)");
    assert_eq!(
        got.external.into_iter().collect::<Vec<_>>(),
        ["FILE", "size_t"]
    );
    assert_eq!(declare_type_string(&til, &ty, &fields(&["fp"]), "f", 8), None);
}

/// An IDA 9 stack frame: a record at stated offsets, each a bit delta from the
/// member before it (`sub_BBA5B0`'s frame in a Rust binary's database, which IDA
/// lists as var_168 at 0, var_158 at 0x10, ..., src at 0x58, the return address at
/// 0x168 and arg_0 at 0x170).
#[test]
fn frame_members_carry_their_offsets() {
    let til = Til::parse(&library(0x13, false, &[], &[])).unwrap();
    let blob = hex(concat!(
        "0d51f1800820013102803102803102803102802002801102402002800a30f18020030805024002080",
        "0",
        "087661725f313638087661725f313538087661725f313438087661725f313338087661725f313238",
        "087661725f31313804737263087661725f313030115f5f72657475726e5f61646472657373066172",
        "675f30",
    ));
    let end = blob.iter().position(|b| *b == 0).unwrap();
    let members = frame_members(&til, &blob[..end], &blob[end + 1..], 8).unwrap();
    let at: Vec<(&str, u64, bool)> = members
        .iter()
        .map(|m| (m.name.as_deref().unwrap(), m.offset, m.special))
        .collect();
    assert_eq!(
        at,
        [
            ("var_168", 0, false),
            ("var_158", 0x10, false),
            ("var_148", 0x20, false),
            ("var_138", 0x30, false),
            ("var_128", 0x40, false),
            ("var_118", 0x50, false),
            ("src", 0x58, false),
            ("var_100", 0x68, false),
            ("__return_address", 0x168, true),
            ("arg_0", 0x170, false),
        ]
    );
    assert!(members.iter().all(|m| m.declaration.is_none() || m.name.as_deref() == Some("arg_0")));
}
