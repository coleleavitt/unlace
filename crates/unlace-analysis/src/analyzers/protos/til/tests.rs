//! Tests for the `.til` reader ([`super`]) over hand-built libraries.

use std::io::Write;

use super::{Kind, Til, is_til, to_typelib};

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
    assert_eq!(
        til.types[2].ty.as_ref().map(|t| &t.kind),
        Some(&Kind::Enum(
            4,
            false,
            vec![
                ("RED".to_string(), 0),
                ("GREEN".to_string(), 1),
                ("BLUE".to_string(), 2)
            ]
        ))
    );
    assert!(til.macros.is_empty());
}

/// A bit-mask enum lists groups: a group of one is a flag, a longer group's
/// first entry is its mask, and its values restart from zero.
#[test]
fn a_bitmask_enum_keeps_its_values_not_its_masks() {
    let mut mode = vec![0x2d];
    mode.extend(dt(2));
    mode.push(0x93);
    mode.extend(dt(1));
    mode.push(0x41);
    mode.extend(dt(3));
    mode.extend([0x46, 0x42, 0x42]);
    let bytes = library(
        0x31,
        false,
        &[],
        &[entry("mode", 1, &mode, &["F_A", "F_MASK", "F_B", "F_C"])],
    );
    let til = Til::parse(&bytes).unwrap();
    let Some(Kind::Enum(4, false, members)) = til.types[0].ty.as_ref().map(|t| &t.kind) else {
        panic!("{:?}", til.types[0].ty)
    };
    let members: Vec<(&str, u64)> = members.iter().map(|(n, v)| (n.as_str(), *v)).collect();
    assert_eq!(members, [("F_A", 1), ("F_B", 2), ("F_C", 4)]);
}

fn macro_bucket(macros: &[(&str, u16, &[u8])], zip: bool) -> Vec<u8> {
    let entries: Vec<Vec<u8>> = macros
        .iter()
        .map(|(name, flag, text)| {
            let mut e = name.as_bytes().to_vec();
            e.push(0);
            e.extend(flag.to_le_bytes());
            e.extend_from_slice(text);
            e.push(0);
            e
        })
        .collect();
    bucket(&entries, zip)
}

/// The macro table follows the types when the header flags `TIL_MAC`; the
/// macros a constant group names render as `M` lines with their values.
#[test]
fn object_like_macros_are_read_and_the_named_ones_render() {
    for zip in [false, true] {
        let mut bytes = library(0x31, zip, &symbols(0x30), &types());
        bytes[10] |= 0x02;
        bytes.extend(macro_bucket(
            &[
                ("OPEN_EXISTING", 0, b"3"),
                ("STATUS_WAIT_0", 0, b"((NTSTATUS)0x00000000L)"),
                ("WAIT_OBJECT_0", 0, b"((STATUS_WAIT_0 ) + 0 )"),
                ("STD_OUTPUT_HANDLE", 0, b"((DWORD)-11)"),
                ("NOT_A_GROUP_MEMBER", 0, b"7"),
                ("MAX", 0x102, b"((\x80) > (\x81) ? (\x80) : (\x81))"),
                ("ODD", 0, b"(\xa0)"),
            ],
            zip,
        ));
        let til = Til::parse(&bytes).unwrap();
        let names: Vec<&str> = til.macros.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "OPEN_EXISTING",
                "STATUS_WAIT_0",
                "WAIT_OBJECT_0",
                "STD_OUTPUT_HANDLE",
                "NOT_A_GROUP_MEMBER"
            ]
        );
        let text = to_typelib(&bytes, "windows x86_64", 8).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for want in [
            "M OPEN_EXISTING *\t3",
            "M WAIT_OBJECT_0 *\t0",
            "M STD_OUTPUT_HANDLE *\t4294967285",
        ] {
            assert!(lines.contains(&want), "missing {want:?} in\n{text}");
        }
        assert!(!text.contains("NOT_A_GROUP_MEMBER"), "{text}");
        assert!(!text.contains("M STATUS_WAIT_0"), "{text}");
    }
}

/// A macro table that cannot be read leaves the rest of the library usable.
#[test]
fn a_broken_macro_table_is_no_macros() {
    let mut bytes = library(0x31, false, &symbols(0x30), &types());
    bytes[10] |= 0x02;
    bytes.extend([5, 0, 0, 0, 9, 0, 0, 0, b'X']);
    let til = Til::parse(&bytes).unwrap();
    assert!(til.macros.is_empty());
    assert_eq!(til.symbols.len(), 3);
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
        "E color * 4 u",
        " 0 RED",
        " 1 GREEN",
        " 2 BLUE",
        "S flags * 12 4",
        " 4 s\tshort",
        " 6 buf\tchar[6]",
        "F add_pt *\tint add_pt(struct pt *p, int n)",
        "F logf *\tint logf(const char *fmt, ...)",
        "F tick *\tvoid tick(void)",
    ] {
        assert!(lines.contains(&want), "missing {want:?} in\n{text}");
    }
    assert!(
        !text.contains(" a\t"),
        "a bit-field has no member of its own:\n{text}"
    );
    assert!(
        lines.contains(&" 0 bits0\tunsigned int"),
        "a bit-field run is one member of its unit:\n{text}"
    );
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
}

/// A template name is spelled as the console's IDA-dialect reader folds it in a
/// declaration (`std::__1::vector<wchar_t>::const_iterator`), so a prototype
/// naming one finds the library's type.
#[test]
fn template_names_fold_like_a_declaration() {
    assert_eq!(
        super::c_name("std::__1::vector<wchar_t>::const_iterator"),
        Some("std____1__vector_wchar_t___const_iterator".to_string())
    );
    assert_eq!(
        super::c_name("std::pair<unsigned long, const wchar_t *>"),
        Some("std__pair_unsignedlong_constwchar_t__".to_string())
    );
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

/// A function type renders as one (`WABOPEN`, which `WABOPEN *` names); under
/// a 32-bit `__stdcall` it is left out, its convention unspellable there.
#[test]
fn a_function_type_renders_as_one() {
    let with_fn = |cm: u8, cc: u8| {
        let mut types = types();
        let mut add = symbols(cc).remove(0);
        let end = add.iter().position(|b| *b == 0).unwrap();
        add.splice(4..end, b"add_fn".iter().copied());
        types.push(add);
        library(cm, false, &[], &types)
    };
    let text = to_typelib(&with_fn(0x31, 0x30), "windows x86_64", 8).unwrap();
    assert!(
        text.contains("T add_fn *\tint (struct pt *p, int n)"),
        "{text}"
    );
    let text = to_typelib(&with_fn(0x53, 0x50), "windows x86", 4).unwrap();
    assert!(!text.contains("add_fn"), "{text}");
}

#[test]
fn a_forward_declaration_and_wchar_t_render() {
    let mut forward = vec![0x0d, 0x01];
    forward.extend(dt(7));
    forward.extend_from_slice(b"sqlite3");
    let unnamed = vec![0x0d, 0x01, 0x01];
    let mut relation = vec![0x2d, 0x01];
    relation.extend(dt(5));
    relation.extend_from_slice(b"_ENUM");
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
            entry("_ENUM", 4, &relation, &[]),
        ],
    );
    let text = to_typelib(&bytes, "windows x86_64", 8).unwrap();
    assert!(text.contains("T _ENUM *\tint"), "{text}");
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
