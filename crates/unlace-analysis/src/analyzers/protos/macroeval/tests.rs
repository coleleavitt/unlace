//! Tests for the macro evaluator ([`super`]) over the spellings the Windows
//! SDK libraries use.

use super::Macros;

fn library() -> Vec<(String, String)> {
    [
        ("ERROR_ACCESS_DENIED", "5L"),
        ("GENERIC_READ", "(0x80000000L)"),
        ("INFINITE", "0xFFFFFFFF"),
        ("STATUS_WAIT_0", "((NTSTATUS)0x00000000L)"),
        ("WAIT_OBJECT_0", "((STATUS_WAIT_0 ) + 0 )"),
        ("STATUS_ABANDONED_WAIT_0", "((DWORD )0x00000080L)"),
        ("WAIT_ABANDONED", "((STATUS_ABANDONED_WAIT_0 ) + 0 )"),
        ("STD_OUTPUT_HANDLE", "((DWORD)-11)"),
        ("INVALID_HANDLE_VALUE", "((HANDLE)((LONG_PTR)-1))"),
        ("STANDARD_RIGHTS_READ", "(READ_CONTROL)"),
        ("READ_CONTROL", "(0x00020000L)"),
        ("SYNCHRONIZE", "(0x00100000L)"),
        ("KEY_QUERY_VALUE", "(0x0001)"),
        ("KEY_ENUMERATE_SUB_KEYS", "(0x0008)"),
        ("KEY_NOTIFY", "(0x0010)"),
        (
            "KEY_READ",
            "((STANDARD_RIGHTS_READ |KEY_QUERY_VALUE |KEY_ENUMERATE_SUB_KEYS |KEY_NOTIFY)&(~SYNCHRONIZE))",
        ),
        ("SQL_DIAG_DFC_SS_BASE", "(-200)"),
        ("SQL_DIAG_DFC_SS_ALTER", "(SQL_DIAG_DFC_SS_BASE-50)"),
        ("FLAG_BIT", "(1 << 31)"),
        ("OCTAL", "0755"),
        ("BYTE_WRAP", "((BYTE)0x1FF)"),
        ("SIGNED_SHORT", "((SHORT)0xFFFF)"),
        ("LONG_CAST", "((long)1)"),
        ("UNKNOWN_CAST", "((FOO_T)1)"),
        ("NEG_SHIFT", "(-8 >> 1)"),
        ("DIV_ZERO", "(1/0)"),
        ("STRING", "\"text\""),
        ("FLOAT", "1.5"),
        ("UNDEFINED", "(NOT_A_MACRO + 1)"),
        ("CYCLE_A", "(CYCLE_B + 1)"),
        ("CYCLE_B", "(CYCLE_A + 1)"),
        ("EMPTY", ""),
        ("TRAILING", "1 2"),
    ]
    .into_iter()
    .map(|(n, v)| (n.to_string(), v.to_string()))
    .collect()
}

#[test]
fn sdk_spellings_evaluate() {
    let lib = library();
    let mut m = Macros::new(&lib);
    for (name, want) in [
        ("ERROR_ACCESS_DENIED", 5),
        ("GENERIC_READ", 0x8000_0000),
        ("INFINITE", 0xffff_ffff),
        ("WAIT_OBJECT_0", 0),
        ("WAIT_ABANDONED", 0x80),
        ("STD_OUTPUT_HANDLE", 0xffff_fff5),
        ("INVALID_HANDLE_VALUE", -1),
        ("KEY_READ", 0x20019),
        ("SQL_DIAG_DFC_SS_ALTER", -250),
        ("FLAG_BIT", 0x8000_0000),
        ("OCTAL", 0o755),
        ("BYTE_WRAP", 0xff),
        ("SIGNED_SHORT", -1),
    ] {
        assert_eq!(m.value(name), Some(want), "{name}");
    }
}

#[test]
fn what_is_not_a_constant_is_unknown() {
    let lib = library();
    let mut m = Macros::new(&lib);
    for name in [
        "LONG_CAST",
        "UNKNOWN_CAST",
        "NEG_SHIFT",
        "DIV_ZERO",
        "STRING",
        "FLOAT",
        "UNDEFINED",
        "CYCLE_A",
        "CYCLE_B",
        "EMPTY",
        "TRAILING",
        "NOT_A_MACRO",
    ] {
        assert_eq!(m.value(name), None, "{name}");
    }
}

/// A parenthesized macro name is an operand, never a cast, even when the
/// macro has no value: `(UNDEFINED) + 0` must not read as `(type)+0`.
#[test]
fn a_parenthesized_macro_is_not_a_cast() {
    let lib: Vec<(String, String)> = [("A", "((UNDEFINED) + 0)"), ("UNDEFINED", "x")]
        .into_iter()
        .map(|(n, v)| (n.to_string(), v.to_string()))
        .collect();
    assert_eq!(Macros::new(&lib).value("A"), None);
}
