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
/// wins, and the rest of the command line is left as it was. The test reads the
/// value `take_global` returns, not the invocation variable it would record,
/// which other tests in this binary read as process-wide state.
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
