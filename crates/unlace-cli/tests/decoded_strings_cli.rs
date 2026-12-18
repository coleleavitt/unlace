//! `unlace strings --decoded`: strings recovered by emulating p-code
//! (`emustrings`), over the `emustr_*` fixtures (fixture README).

use serde_json::Value as Json;

use crate::common;
use common::{fixture, run_unlace};

fn decoded(binary: &str, extra: &[&str]) -> String {
    let path = fixture(binary);
    let mut argv = vec!["strings", path.as_str(), "--decoded"];
    argv.extend_from_slice(extra);
    let (out, err, code) = run_unlace(&argv);
    assert_eq!(code, 0, "{err}");
    out
}

/// Rows as `(kind, function, args, text)`.
fn rows(text: &str) -> Vec<(String, String, String, String)> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            (
                c[0].to_string(),
                c[1].to_string(),
                c[2].to_string(),
                c[6].to_string(),
            )
        })
        .collect()
}

fn has(rows: &[(String, String, String, String)], kind: &str, func: &str, text: &str) -> bool {
    rows.iter()
        .any(|r| r.0 == kind && r.1.starts_with(func) && r.3 == text)
}

#[test]
fn decoding_loops_and_their_callers_give_up_their_strings_on_x86_64() {
    let out = decoded("emustr_decode_x86_64", &[]);
    let r = rows(&out);
    assert!(
        has(
            &r,
            "decoded",
            "xor_decode@",
            "http://c2.example.net/gate.php"
        ),
        "{out}"
    );
    assert!(
        has(
            &r,
            "decoded",
            "sub_1260@",
            "Software\\\\Microsoft\\\\Windows\\\\Run"
        ),
        "{out}"
    );
    // The compiler unrolled and vectorized this one: no loop, a 16-byte pxor.
    assert!(
        has(&r, "decoded", "unscramble@", "cmd.exe /c whoami"),
        "{out}"
    );
    assert!(
        has(&r, "returned", "get_url@", "http://c2.example.net/gate.php"),
        "{out}"
    );
    assert!(
        has(
            &r,
            "returned",
            "get_key@",
            "Software\\\\Microsoft\\\\Windows\\\\Run"
        ),
        "{out}"
    );
}

#[test]
fn the_same_decoders_give_up_their_strings_on_aarch64() {
    let out = decoded("emustr_decode_aarch64.so", &[]);
    let r = rows(&out);
    assert!(
        has(
            &r,
            "decoded",
            "xor_decode@",
            "http://c2.example.net/gate.php"
        ),
        "{out}"
    );
    assert!(
        has(&r, "decoded", "unscramble@", "cmd.exe /c whoami"),
        "{out}"
    );
    assert!(
        has(
            &r,
            "returned",
            "get_key@",
            "Software\\\\Microsoft\\\\Windows\\\\Run"
        ),
        "{out}"
    );
}

#[test]
fn a_swift_enum_answers_per_case_through_uppercased() {
    let out = decoded("emustr_swift_arm64.dylib", &[]);
    let r = rows(&out);
    // "chess_pvp_match" is a small string built from MOVZ/MOVK immediates;
    // `wireName()` hands it to the `String.uppercased()` import, which is modeled.
    assert!(
        r.iter().any(|x| x.1.starts_with("emustr.Mode.wireName()@")
            && x.2 == "0"
            && x.3 == "CHESS_PVP_MATCH"),
        "{out}"
    );
    assert!(
        has(
            &r,
            "returned",
            "emustr.Mode.serialized()@",
            "chess_pvp_match"
        ),
        "{out}"
    );
    // A longer literal is an immortal string; its uppercase copy lives on the heap.
    assert!(
        has(
            &r,
            "returned",
            "emustr.Mode.wireName()@",
            "LEGENDARY_PRACTICE_SESSION"
        ),
        "{out}"
    );
    // A jump-table switch (twelve cases).
    assert!(
        has(&r, "returned", "emustr.Lesson.key()@", "KAPPA_SCORE"),
        "{out}"
    );
}

#[test]
fn the_json_report_counts_and_names_each_string() {
    let path = fixture("emustr_decode_x86_64");
    let (out, err, code) = run_unlace(&["strings", &path, "--decoded", "--json"]);
    assert_eq!(code, 0, "{err}");
    let v: Json = serde_json::from_str(&out).expect("JSON");
    assert_eq!(v["exhausted"], Json::Bool(false));
    let strings = v["strings"].as_array().expect("strings");
    assert_eq!(v["count"].as_u64(), Some(strings.len() as u64));
    let row = strings
        .iter()
        .find(|s| s["text"] == "cmd.exe /c whoami")
        .expect("the unscrambled command");
    assert_eq!(row["kind"], "decoded");
    assert_eq!(row["function"]["name"], "unscramble");
    assert_eq!(row["storage"], "image");
}

#[test]
fn decoded_flags_need_decoded() {
    let path = fixture("emustr_decode_x86_64");
    let (_, err, code) = run_unlace(&["strings", &path, "--max-tag", "3"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("need --decoded"), "{err}");
}
