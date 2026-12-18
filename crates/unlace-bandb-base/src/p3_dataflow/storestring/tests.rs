use super::*;

#[test]
fn text_reads_narrow_wide_and_utf8() {
    assert_eq!(text(b"hello\0xx", 1, false), Some(("hello".into(), true)));
    assert_eq!(
        text(b"k\0e\0r\0n\0\0\0", 2, false),
        Some(("kern".into(), true))
    );
    assert_eq!(text(b"\0k\0e\0\0", 2, true), Some(("ke".into(), true)));
    assert_eq!(
        text(b"k\0\0\0e\0\0\0\0\0\0\0", 4, false),
        Some(("ke".into(), true))
    );
    assert_eq!(
        text("caf\u{e9}!\0".as_bytes(), 1, false),
        Some(("caf\u{e9}!".into(), true))
    );
    assert_eq!(text(b"ab\x01", 1, false), Some(("ab".into(), false)));
    assert_eq!(text(b"\xff\xfeab", 1, false), None);
    assert_eq!(text(b"\0abc", 1, false), None);
}

#[test]
fn wordlike_wants_letters_and_variety() {
    assert!(wordlike("hello"));
    assert!(wordlike("kernel32.dll"));
    assert!(!wordlike("1234"));
    assert!(!wordlike("AAAA"));
    assert!(!wordlike("%%%x"));
}

fn store(off: i64, bytes: &[u8]) -> Store {
    Store {
        at: 0,
        op: OpId::default(),
        off,
        bytes: bytes.to_vec(),
    }
}

#[test]
fn overlapping_stores_spell_the_later_bytes() {
    let a = store(0, b"secret k");
    let b = store(7, b"key\0");
    assert_eq!(spelled(&[&a, &b]), Some((0, "secret key".to_string(), 11)));
}

#[test]
fn a_window_needs_a_terminator_then_only_zeros() {
    let a = store(0, b"hello wo");
    let b = store(8, b"rld!");
    assert_eq!(spelled(&[&a, &b]), None);
    let c = store(8, b"ld\0x");
    assert_eq!(spelled(&[&a, &c]), None);
    let d = store(8, b"rld\0");
    assert_eq!(spelled(&[&a, &d]), Some((0, "hello world".to_string(), 12)));
}

#[test]
fn a_gap_is_not_a_string() {
    let a = store(0, b"hell");
    let b = store(8, b"o\0\0\0");
    assert_eq!(spelled(&[&a, &b]), None);
}
