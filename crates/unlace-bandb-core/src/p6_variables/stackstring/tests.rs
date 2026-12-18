use super::*;

fn write(off: intb, bytes: &[u8]) -> Write {
    Write {
        off,
        size: bytes.len() as int4,
        bytes: bytes.to_vec(),
        block: BlockId::default(),
        fold: None,
    }
}

fn spell(writes: &[Write], sized: &[uintb]) -> Option<(usize, int4)> {
    let run: Vec<&Write> = writes.iter().collect();
    recognize(&run, false, sized)
}

#[test]
fn a_terminated_build_of_mixed_widths_is_a_string() {
    let w = [
        write(-40, b"CreatePr"),
        write(-32, b"oces"),
        write(-28, b"sA"),
        write(-26, b"\0"),
    ];
    assert_eq!(spell(&w, &[]), Some((4, 1)));
}

#[test]
fn the_buffer_ends_with_the_store_that_holds_the_terminator() {
    let w = [
        write(-24, b"hello, w"),
        write(-16, b"orld\0\0\0\0"),
        write(-8, b"tail"),
    ];
    assert_eq!(spell(&w, &[]), Some((2, 1)));
}

#[test]
fn utf16_and_utf32_read_at_their_width() {
    let w = [write(-32, b"k\0e\0r\0n\0"), write(-24, b"e\0l\0\0\0")];
    assert_eq!(spell(&w, &[]), Some((2, 2)));
    let w = [
        write(-32, b"k\0\0\0e\0\0\0"),
        write(-24, b"r\0\0\0n\0\0\0"),
        write(-16, b"\0\0\0\0"),
    ];
    assert_eq!(spell(&w, &[]), Some((3, 4)));
}

#[test]
fn short_numeric_or_repetitive_text_is_not_a_string() {
    assert_eq!(spell(&[write(-8, b"abc\0")], &[]), None);
    assert_eq!(spell(&[write(-8, b"1234567\0")], &[]), None);
    assert_eq!(spell(&[write(-8, b"AAAAAAA\0")], &[]), None);
}

#[test]
fn an_unterminated_run_needs_its_length_passed_to_a_call() {
    let bytes: Vec<Write> = b"kernel32.dll"
        .iter()
        .enumerate()
        .map(|(i, b)| write(-12 + i as intb, &[*b]))
        .collect();
    assert_eq!(spell(&bytes, &[]), None);
    assert_eq!(spell(&bytes, &[12]), Some((12, 1)));
    assert_eq!(spell(&bytes, &[11]), None);
}

#[test]
fn an_unterminated_integer_array_is_not_a_string() {
    let w = [
        write(-16, b"DCBA"),
        write(-12, b"HGFE"),
        write(-8, b"LKJI"),
        write(-4, b"PONM"),
    ];
    assert_eq!(spell(&w, &[16]), None);
}

#[test]
fn branches_that_fill_one_buffer_merge_into_its_union() {
    let a = Buffer {
        start: -30,
        size: 6,
        width: 1,
    };
    let b = Buffer {
        start: -30,
        size: 5,
        width: 1,
    };
    let c = Buffer {
        start: -16,
        size: 4,
        width: 2,
    };
    let merged = merge(vec![(a, Vec::new()), (b, Vec::new()), (c, Vec::new())]);
    let buffers: Vec<Buffer> = merged.into_iter().map(|(b, _)| b).collect();
    assert_eq!(buffers, vec![a, c]);
}
