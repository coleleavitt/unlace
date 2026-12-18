use crate::common;

/// `unlace swift`: the fixture's types, fields, enum cases and CodingKeys,
/// read from the reflection metadata alone.
#[test]
fn swift_lists_types_cases_and_coding_keys() {
    let binary = common::fixture("swift_reflect_elf");
    let (out, stderr, rc) = common::run_unlace(&["swift", binary.as_str(), "--json"]);
    assert_eq!(rc, 0, "{stderr}");
    let doc: serde_json::Value = serde_json::from_str(&out).unwrap();
    let counts = &doc["counts"];
    assert_eq!(counts["types"], 11, "{counts}");
    assert_eq!(counts["enums"], 5, "{counts}");
    assert_eq!(counts["cases"], 21, "{counts}");
    assert_eq!(counts["coding_keys"], 2, "{counts}");
    let types = doc["types"].as_array().unwrap();
    let ty = |name: &str| {
        types
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("no {name}: {out}"))
    };
    let request = ty("reflfix.SessionEndRequest");
    assert_eq!(
        request["coding_keys"]["keys"],
        serde_json::json!([
            "clientActivityUuid",
            "chessMatchEndState",
            "xpGained",
            "elements"
        ])
    );
    assert_eq!(request["fields"][1]["type"], "Swift.String?");
    assert_eq!(request["fields"][1]["offset"], 16);
    assert_eq!(ty("reflfix.Renamed")["coding_keys"]["raw_values"], true);
    assert_eq!(
        ty("reflfix.Outcome")["cases"][1],
        serde_json::json!({"tag": 1, "name": "loss", "payload": "(reason: Swift.String)"})
    );

    let (text, stderr, rc) =
        common::run_unlace(&["swift", binary.as_str(), "--codable", "--type", "Session"]);
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        text.contains(
            "    coding keys: clientActivityUuid, chessMatchEndState, xpGained, elements\n"
        ),
        "{text}"
    );
    assert!(text.ends_with(
        "1 types (1 structs, 0 classes, 0 enums), 4 stored properties, 0 enum cases, \
         1 with CodingKeys (4 keys), 2 conformances\n"
    ));
}

/// A switch over a payload-less enum's value labels its cases by name: the
/// `rawValue` witness of `ElementType` reads `*self`, which the metadata
/// types as the enum.
#[test]
fn a_switch_over_a_swift_enum_names_its_cases() {
    let binary = common::fixture("swift_reflect_elf");
    let decompile = |extra: &[&str]| {
        let mut args = vec!["decompile", binary.as_str(), "0x55c0"];
        args.extend_from_slice(extra);
        let (out, stderr, rc) = common::run_unlace(&args);
        assert_eq!(rc, 0, "{stderr}");
        out
    };
    let named = decompile(&[]);
    assert!(named.contains("(reflfix.ElementType *self,"), "{named}");
    assert!(named.contains("switch(*self) {"), "{named}");
    for case in ["assist", "meaningGuess", "translate"] {
        assert!(named.contains(&format!("case {case}:")), "{named}");
    }
    let off = decompile(&["--option", "swifttypes", "off"]);
    assert!(!off.contains("case meaningGuess:"), "{off}");
}

/// An enum member the export trie names declares its by-value `self` as the
/// enum, so its comparisons name the cases.
#[test]
fn an_exported_enum_member_takes_the_enum() {
    let binary = common::fixture("swift_reflect_macho");
    let (out, stderr, rc) = common::run_unlace(&["decompile", binary.as_str(), "0x100004f9c"]);
    assert_eq!(rc, 0, "{stderr}");
    assert!(
        out.starts_with("long reflfix.ElementType.serialized()(reflfix.ElementType self)"),
        "{out}"
    );
    assert!(out.contains("if (self == meaningGuess)"), "{out}");
}
