use crate::common;

fn decompile(fixture: &str, addr: &str, extra: &[&str]) -> String {
    let binary = common::fixture(fixture);
    let mut args = vec!["decompile", binary.as_str(), addr];
    args.extend_from_slice(extra);
    let (out, stderr, rc) = common::run_unlace(&args);
    assert_eq!(rc, 0, "{stderr}");
    out
}

/// `swiftstr`: a returned Swift string literal prints as one value, the
/// small strings of 1 to 15 bytes, the immortal ones past 15, and the ones
/// whose object word the compiler ORs together after a join. Off, the two
/// words stay constants.
#[test]
fn a_returned_string_literal_is_one_value() {
    for (fixture, addr) in [
        ("swift_strwhole_elf", "0x37f0"),
        ("swift_strwhole_arm64", "0x100004268"),
    ] {
        let on = decompile(fixture, addr, &[]);
        for lit in [
            "return \"assist\";",
            "return \"meaning_guess\";",
            "return \"component_intro\";",
            "return \"a_literal_longer_than_fifteen\";",
            "return \"another_literal_past_sixteen\";",
            "return \"caf\u{e9}\";",
        ] {
            assert!(on.contains(lit), "{fixture}: {lit}\n{on}");
        }
        for lit in [
            "\"character_trace\"",
            "\"speak_recall\"",
            "\"musicStaffDrag\"",
        ] {
            assert!(on.contains(lit), "{fixture}: {lit}\n{on}");
        }
        // On arm64 the switch's own edge into the shared `partial_*` tail
        // keeps that return a pair, so only the x86-64 build returns a string
        // on every path.
        if fixture == "swift_strwhole_elf" {
            assert!(on.starts_with("Swift.String "), "{fixture}\n{on}");
        }
        assert!(!on.contains("0x5f676e696e61656d"), "{fixture}\n{on}");
        assert!(!on.contains("| 0xef65000000000000"), "{fixture}\n{on}");
        let off = decompile(fixture, addr, &["--option", "swiftstr", "off"]);
        assert!(off.contains("0x5f676e696e61656d"), "{fixture}\n{off}");
        assert!(!off.contains("\"meaning_guess\""), "{fixture}\n{off}");
    }
}

/// A string chosen by a switch and stored into a class field is one store of
/// the literal; a string picked by a `csel` pair of one condition is one
/// conditional assignment.
#[test]
fn a_stored_or_selected_string_literal_is_one_value() {
    for (fixture, store, select) in [
        ("swift_strwhole_elf", "0x3ac0", "0x3be0"),
        ("swift_strwhole_arm64", "0x10000456c", "0x1000046b0"),
    ] {
        let stored = decompile(fixture, store, &[]);
        assert!(stored.contains("a0->label = v"), "{fixture}\n{stored}");
        for lit in ["image_match", "chess_match", "dialogue_tap", "syllable_tap"] {
            assert!(
                stored.contains(&format!("= \"{lit}\";")),
                "{fixture}\n{stored}"
            );
        }
        assert!(
            !stored.contains("_countAndFlagsBits ="),
            "{fixture}\n{stored}"
        );
        let picked = decompile(fixture, select, &[]);
        assert!(picked.contains("\"sessionStart\""), "{fixture}\n{picked}");
        assert!(picked.contains("\"sessionEnd\""), "{fixture}\n{picked}");
        assert!(!picked.contains("0x"), "{fixture}\n{picked}");
        assert!(
            !picked.contains("{\n  }"),
            "no empty if: {fixture}\n{picked}"
        );
        let off = decompile(fixture, store, &["--option", "swiftstr", "off"]);
        assert!(off.contains("_countAndFlagsBits = "), "{fixture}\n{off}");
    }
}
