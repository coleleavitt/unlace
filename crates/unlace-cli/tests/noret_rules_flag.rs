//! `--noret-rules FILE` reaches the no-return pass from any position and in
//! both spellings, through the invocation variable the CLI records.

use crate::common::{fixture, run_unlace, scratch_file};

/// A rule renaming fauxware's `accepted` to `exit` makes its call no-return,
/// which it is not without the file.
#[test]
fn the_rule_file_reaches_the_noreturn_pass() {
    let rules = scratch_file("noret-rules", "txt");
    std::fs::write(&rules, "wrap ^accepted$ exit\n").unwrap();
    let rules = rules.to_str().unwrap();
    let bin = fixture("fauxware");
    let (out, err, code) = run_unlace(&["decompile", &bin, "main"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("return accepted();"), "{out}");
    for args in [
        ["decompile", "--noret-rules", rules, &bin, "main"]
            .map(String::from)
            .to_vec(),
        ["decompile", &bin, "main", &format!("--noret-rules={rules}")]
            .map(String::from)
            .to_vec(),
    ] {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (out, err, code) = run_unlace(&args);
        assert_eq!(code, 0, "{args:?}: {err}");
        assert!(out.contains("accepted(); // no-return"), "{args:?}:\n{out}");
    }
}
