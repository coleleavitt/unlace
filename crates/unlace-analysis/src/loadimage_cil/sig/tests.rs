use super::*;

/// `ELEMENT_TYPE_ARRAY int32` of `rank` (a one-byte compressed integer or the
/// four-byte form), with no sizes and no lower bounds.
fn array(rank: &[u8]) -> Vec<u8> {
    [&[0x14, 0x08][..], rank, &[0, 0]].concat()
}

#[test]
fn an_array_rank_past_the_runtime_limit_is_malformed() {
    assert_eq!(
        type_spec(&array(&[2])),
        Some(CilType::Array(Box::new(CilType::I4), 2))
    );
    assert_eq!(type_spec(&array(&[32])).map(|_| ()), Some(()));
    assert_eq!(type_spec(&array(&[33])), None);
    assert_eq!(type_spec(&array(&[0xdf, 0xff, 0xff, 0xff])), None);
}
