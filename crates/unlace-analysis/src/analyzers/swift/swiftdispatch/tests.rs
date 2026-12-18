use super::member_ident;

#[test]
fn members_become_identifiers() {
    assert_eq!(member_ident("area()").as_deref(), Some("area"));
    assert_eq!(member_ident("scaled(by:)").as_deref(), Some("scaled_by"));
    assert_eq!(
        member_ident("sides.getter").as_deref(),
        Some("sides_getter")
    );
    assert_eq!(
        member_ident("init(rawValue:)").as_deref(),
        Some("init_rawValue")
    );
    assert_eq!(member_ident("<=(_:_:)").as_deref(), Some("op_lt_eq"));
    assert_eq!(
        member_ident("subscript(_:).getter").as_deref(),
        Some("subscript_getter")
    );
    assert_eq!(member_ident("f(a b:)"), None);
}
