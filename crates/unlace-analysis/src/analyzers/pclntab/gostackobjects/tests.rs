//! Unit tests for the `FUNCDATA_StackObjects` record decoder.

use super::super::End;
use super::*;

fn record(off: i32, size: i32, ptrdata: i32, gcdataoff: u32) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend(off.to_le_bytes());
    b.extend(size.to_le_bytes());
    b.extend(ptrdata.to_le_bytes());
    b.extend(gcdataoff.to_le_bytes());
    b
}

#[test]
fn records_decode_in_order() {
    let mut body = record(-24, 16, 8, 0);
    body.extend(record(8, 8, 0, 4));
    assert_eq!(
        parse(&body, End::Little),
        Some(vec![
            StackObject {
                off: -24,
                size: 16,
                ptrdata: 8,
                gcdataoff: 0,
            },
            StackObject {
                off: 8,
                size: 8,
                ptrdata: 0,
                gcdataoff: 4,
            },
        ])
    );
}

#[test]
fn partial_record_is_rejected() {
    let mut body = record(-24, 16, 8, 0);
    body.pop();
    assert_eq!(parse(&body, End::Little), None);
}

#[test]
fn negative_size_is_rejected() {
    assert_eq!(parse(&record(-8, -1, 0, 0), End::Little), None);
}

#[test]
fn pointer_words_read_one_bit_per_word_lsb_first() {
    // Nine words: bits 0 and 2 of byte 0, and bit 0 of byte 1 (word 8).
    assert_eq!(
        pointer_words(&[0b0000_0101, 0b1], 72, 8),
        Some(vec![0, 2, 8])
    );
    assert_eq!(pointer_words(&[0b1], 8, 8), Some(vec![0]));
}

#[test]
fn pointer_words_pointer_free_and_rejected_inputs() {
    assert_eq!(pointer_words(&[], 0, 8), Some(Vec::new()));
    assert_eq!(pointer_words(&[0xff], -8, 8), None);
    assert_eq!(pointer_words(&[0xff], 72, 8), None);
}

#[test]
fn an_oversized_object_is_not_read() {
    let bits = vec![0xffu8; MAX_OBJECT_WORDS / 8 + 1];
    assert!(pointer_words(&bits, (MAX_OBJECT_WORDS as i32) * 8, 8).is_some());
    assert_eq!(
        pointer_words(&bits, (MAX_OBJECT_WORDS as i32 + 8) * 8, 8),
        None
    );
}
