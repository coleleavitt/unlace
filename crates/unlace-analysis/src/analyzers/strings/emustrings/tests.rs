use super::*;

#[test]
fn printable_pieces_split_on_control_bytes() {
    let b = b"\x01\x02hello\x00wor\x00longer text\xff";
    let pieces: Vec<&[u8]> = printable_pieces(b, 4).into_iter().map(|(_, p)| p).collect();
    assert_eq!(pieces, vec![&b"hello"[..], &b"longer text"[..]]);
}

#[test]
fn text_needs_the_minimum_length_and_no_controls() {
    assert_eq!(
        text_of(b"CHESS_PVP_MATCH", 4).as_deref(),
        Some("CHESS_PVP_MATCH")
    );
    assert_eq!(text_of(b"abc", 4), None);
    assert_eq!(text_of(b"ab\x07cd", 4), None);
    assert_eq!(text_of(b"tab\there", 4).as_deref(), Some("tab\there"));
}
