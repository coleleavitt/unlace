use super::*;

/// A `kernelcache` value is refused before it can reach a console script,
/// which would read only its first word.
#[test]
fn kernelcache_values_are_checked_whole() {
    let argv = |v: &str| ["--option", "kernelcache", v].map(String::from).to_vec();
    let mut i = 0;
    assert!(
        take_option(&argv("two words"), &mut i)
            .unwrap_err()
            .contains("kernelcache")
    );
    let mut i = 0;
    assert_eq!(
        take_option(&argv("IOSurface"), &mut i).unwrap().1,
        "IOSurface"
    );
}

/// `--noret-rules` is taken from any position in both spellings, the last value
/// wins, and the rest of the command line is left as it was. The invocation
/// variable it records is process-wide state other tests here read, so
/// `tests/noret_rules_flag.rs` checks the recorded file in its own process.
#[test]
fn noret_rules_flag_is_taken_from_any_position() {
    let mut argv: Vec<String> = [
        "functions",
        "--noret-rules",
        "rules.txt",
        "prog",
        "--noret-rules=more.txt",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        take_global(&mut argv, "--noret-rules").unwrap().as_deref(),
        Some("more.txt")
    );
    assert_eq!(argv, ["functions", "prog"]);
}
