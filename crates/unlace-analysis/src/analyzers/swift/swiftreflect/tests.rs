//! The catalog of `swift_reflect_elf` and `swift_reflect_macho` (one source,
//! built for x86-64 Linux and arm64 iOS), checked against the source.

use super::*;

fn catalog_of(name: &str) -> Catalog {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(path).unwrap();
    let file = object::File::parse(&*bytes).unwrap();
    catalog(&file, &bytes).expect("the fixture has reflection sections")
}

fn find<'a>(c: &'a Catalog, name: &str) -> &'a Type {
    c.types
        .iter()
        .find(|t| t.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

fn case_names(t: &Type) -> Vec<&str> {
    t.cases.iter().map(|c| c.name.as_str()).collect()
}

fn both() -> [Catalog; 2] {
    [
        catalog_of("swift_reflect_elf"),
        catalog_of("swift_reflect_macho"),
    ]
}

#[test]
fn enum_cases_come_in_tag_order_with_their_payloads() {
    for c in both() {
        let element = find(&c, "reflfix.ElementType");
        assert_eq!(element.kind, ContextKind::Enum);
        assert_eq!(
            case_names(element),
            [
                "assist",
                "componentDetect",
                "meaningGuess",
                "characterMatch",
                "dialogue",
                "flashcard",
                "listen",
                "translate"
            ]
        );
        assert!(element.cases.iter().all(|c| c.payload.is_none()));
        assert!(
            element
                .protocols
                .contains(&"reflfix.KeyValueStoreCodable".to_string())
        );

        let outcome = find(&c, "reflfix.Outcome");
        let rows: Vec<(u32, &str, Option<&str>)> = outcome
            .cases
            .iter()
            .map(|c| (c.tag, c.name.as_str(), c.payload.as_deref()))
            .collect();
        assert_eq!(
            rows,
            [
                (0, "win", Some("(score: Swift.Int)")),
                (1, "loss", Some("(reason: Swift.String)")),
                (2, "draw", None),
                (3, "abandoned", None),
            ]
        );

        let expr = find(&c, "reflfix.Expr");
        let rows: Vec<(&str, Option<&str>, bool)> = expr
            .cases
            .iter()
            .map(|c| (c.name.as_str(), c.payload.as_deref(), c.indirect))
            .collect();
        assert_eq!(
            rows,
            [
                ("num", Some("Swift.Int"), true),
                ("add", Some("(reflfix.Expr, reflfix.Expr)"), true),
                ("zero", None, false),
            ]
        );
    }
}

#[test]
fn stored_properties_have_types_and_static_offsets() {
    for c in both() {
        let req = find(&c, "reflfix.SessionEndRequest");
        let rows: Vec<(&str, Option<&str>, Option<u32>, bool)> = req
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.type_name.as_deref(), f.offset, f.mutable))
            .collect();
        assert_eq!(
            rows,
            [
                ("clientActivityUuid", Some("Swift.String"), Some(0), true),
                (
                    "chessMatchEndState",
                    Some("Swift.String?"),
                    Some(0x10),
                    true
                ),
                ("xpGained", Some("Swift.Int"), Some(0x20), true),
                ("elements", Some("[Swift.String]"), Some(0x28), true),
            ]
        );
        assert_eq!(
            req.protocols,
            ["Swift.Decodable".to_string(), "Swift.Encodable".to_string()]
        );

        let session = find(&c, "reflfix.Session");
        let rows: Vec<(&str, Option<u32>)> = session
            .fields
            .iter()
            .map(|f| (f.name.as_str(), f.offset))
            .collect();
        assert_eq!(
            rows,
            [
                ("id", Some(0x10)),
                ("name", Some(0x18)),
                ("kind", Some(0x28)),
                ("outcome", Some(0x30)),
                ("origin", Some(0x48)),
            ]
        );
        assert_eq!(
            session.fields[2].type_name.as_deref(),
            Some("reflfix.ElementType")
        );

        // A generic type's layout is the runtime's: names and types only.
        let boxed = find(&c, "reflfix.Box");
        assert!(boxed.generic && boxed.metadata.is_none());
        assert_eq!(boxed.fields[0].type_name.as_deref(), Some("A"));
        assert!(boxed.fields.iter().all(|f| f.offset.is_none()));
    }
}

#[test]
fn coding_keys_attach_to_their_codable_type() {
    for c in both() {
        let req = find(&c, "reflfix.SessionEndRequest");
        assert_eq!(
            req.coding_keys,
            Some(CodingKeys {
                enum_name: "reflfix.SessionEndRequest.CodingKeys".to_string(),
                keys: vec![
                    "clientActivityUuid".to_string(),
                    "chessMatchEndState".to_string(),
                    "xpGained".to_string(),
                    "elements".to_string(),
                ],
                raw_values: false,
            })
        );
        // `enum CodingKeys: String` may rename a key (`alpha = "a_l_p_h_a"`).
        let renamed = find(&c, "reflfix.Renamed").coding_keys.as_ref().unwrap();
        assert_eq!(renamed.keys, ["alpha", "beta"]);
        assert!(renamed.raw_values);
        assert_eq!(
            c.types.iter().filter(|t| t.coding_keys.is_some()).count(),
            2
        );
    }
}

/// A C struct imported under another name is spelled by its ABI name, the
/// one its mangling and the runtime use, in the listing and in field types.
#[test]
fn an_imported_type_is_named_by_its_abi_name() {
    for c in both() {
        let point = find(&c, "__C.DUOPoint");
        assert_eq!(point.swift_name.as_deref(), Some("DuoPoint"));
        let origin = &find(&c, "reflfix.Session").fields[4];
        assert_eq!(origin.type_name.as_deref(), Some("__C.DUOPoint"));
    }
}

/// A noncopyable type is listed in the second type section only.
#[test]
fn the_second_type_section_is_read() {
    for c in both() {
        let ticket = find(&c, "reflfix.Ticket");
        assert_eq!(ticket.fields[0].name, "serial");
        assert_eq!(c.types.len(), 11);
    }
}
