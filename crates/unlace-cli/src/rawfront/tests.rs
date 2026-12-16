use super::*;

fn fixture(name: &str) -> String {
    format!(
        "{}/../unlace-analysis/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
    args.windows(2)
        .filter(|w| w[0] == flag)
        .map(|w| w[1].as_str())
        .collect()
}

#[test]
fn a_flag_without_its_value_is_an_error() {
    let mut args = strings(&["x.bin", "--svd"]);
    assert!(take_flag(&mut args, "--svd").is_err());
    let mut args = strings(&["x.bin", "--svd", "--json"]);
    assert!(take_flag(&mut args, "--svd").is_err());
    let mut args = strings(&["x.bin", "--svd", "d.svd", "--json"]);
    assert_eq!(
        take_flag(&mut args, "--svd").unwrap().as_deref(),
        Some("d.svd")
    );
    assert_eq!(args, ["x.bin", "--json"]);
    assert!(prepare("decompile-all", &strings(&["x.bin", "--svd"]), None).is_err());
}

#[test]
fn help_is_left_to_the_subcommand() {
    let args = strings(&["missing.bin", "--help", "--svd"]);
    assert_eq!(
        prepare("decompile", &args, None).unwrap().args.clone(),
        args
    );
}

#[test]
fn only_real_mach_o_magics_are_objects() {
    assert!(is_object(&[0xfe, 0xed, 0xfa, 0xcf]));
    assert!(is_object(&[0xcf, 0xfa, 0xed, 0xfe]));
    assert!(is_object(&[0xce, 0xfa, 0xed, 0xfe]));
    assert!(is_object(&[0xca, 0xfe, 0xba, 0xbe]));
    assert!(!is_object(&[0xfe, 0xfa, 0x00, 0x20]));
    assert!(!is_object(&[0xca, 0xed, 0x00, 0x20]));
}

#[test]
fn an_explicit_arm_target_still_probes_the_vector_table() {
    let bin = fixture("cortexm3_raw.bin");
    let args = strings(&[&bin, "--target", "ARM:LE:32:Cortex"]);
    let out = prepare("decompile-all", &args, None).unwrap().args.clone();
    assert!(out.iter().any(|a| a == "--raw-image"), "{out:?}");
    assert_eq!(after(&out, "--base"), ["0x8000000"]);
    assert!(!after(&out, "--entry").is_empty());
}

#[test]
fn a_hex_with_an_explicit_target_still_probes_the_vector_table() {
    let hex = fixture("cortexm3_raw.hex");
    let args = strings(&[&hex, "--target", "ARM:LE:32:Cortex"]);
    let out = prepare("decompile-all", &args, None).unwrap().args.clone();
    assert_eq!(after(&out, "--base").len(), 1, "{out:?}");
    assert!(
        after(&out, "--define-function")
            .iter()
            .any(|d| d.ends_with("=Reset_Handler")),
        "{out:?}"
    );
}

#[test]
fn a_callers_assertion_follows_the_svd_declarations() {
    let bin = fixture("cortexm3_raw.bin");
    let svd = fixture("cortexm3_raw.svd");
    let mine = "data 0x40011000 int mine";
    let args = strings(&[&bin, "--assert", mine, "--svd", &svd]);
    let out = prepare("decompile-all", &args, None).unwrap().args.clone();
    let asserts = after(&out, "--assert");
    let caller = asserts.iter().position(|a| *a == mine).unwrap();
    let generated = asserts
        .iter()
        .position(|a| a.starts_with("data ") && *a != mine)
        .expect("an SVD data declaration");
    assert!(generated < caller, "{asserts:?}");
}

#[test]
fn an_ida_database_takes_the_svd_too() {
    let db = format!("{}/tests/fixtures/idb/cat.i64", env!("CARGO_MANIFEST_DIR"));
    let svd = fixture("cortexm3_raw.svd");
    let args = strings(&[&db, "--target", "x86:LE:64:default", "--svd", &svd]);
    let prepared = prepare("decompile-all", &args, None).unwrap();
    assert!(
        after(&prepared.args, "--assert")
            .iter()
            .any(|a| a.starts_with("typedef struct")),
        "{:?}",
        prepared.args
    );
}
