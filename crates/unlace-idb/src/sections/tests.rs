use super::*;
use std::io::Write;

#[test]
fn output_past_the_limit_is_an_error_not_a_truncation() {
    let plain = vec![7u8; 100];
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(&plain).unwrap();
    let packed = z.finish().unwrap();
    assert_eq!(
        inflate_limited(&packed, Compression::Zlib, 100).unwrap(),
        plain
    );
    assert!(inflate_limited(&packed, Compression::Zlib, 99).is_err());
}

#[test]
fn a_stored_section_past_the_limit_is_refused_before_it_is_copied() {
    assert_eq!(
        inflate_limited(&[1, 2, 3], Compression::None, 3).unwrap(),
        [1, 2, 3]
    );
    assert!(inflate_limited(&[1, 2, 3, 4], Compression::None, 3).is_err());
}
