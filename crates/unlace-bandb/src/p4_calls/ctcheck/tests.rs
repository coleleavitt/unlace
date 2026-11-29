use super::*;

fn sink<'a>(what: &'static str, out: Option<u32>, ins: &'a [Option<u32>]) -> CtStep<'a, u32> {
    CtStep {
        sink: Some((what, 1)),
        out,
        ins,
    }
}

fn op<'a>(out: Option<u32>, ins: &'a [Option<u32>]) -> CtStep<'a, u32> {
    CtStep {
        sink: None,
        out,
        ins,
    }
}

#[test]
fn a_secret_parameter_reaches_a_branch() {
    let steps = [sink("a conditional branch", None, &[None, Some(1)])];
    assert_eq!(
        reach(&steps, &[(1, "key")]),
        vec![CtReach {
            step: 0,
            source: "key",
            sink: "a conditional branch"
        }]
    );
}

#[test]
fn secret_taint_flows_through_arithmetic_to_an_address() {
    let steps = [
        op(Some(11), &[Some(10), Some(2)]),
        sink("a memory address", None, &[None, Some(11)]),
    ];
    let found = reach(&steps, &[(10, "nonce")]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].step, 1);
    assert_eq!(found[0].source, "nonce");
}

#[test]
fn a_public_value_is_not_reported() {
    let steps = [sink("a shift amount", None, &[None, Some(3)])];
    assert!(reach(&steps, &[(1, "key")]).is_empty());
}

#[test]
fn only_the_sensitive_slot_counts() {
    let steps = [CtStep {
        sink: Some(("a conditional branch", 1)),
        out: None,
        ins: &[Some(1), None],
    }];
    assert!(reach(&steps, &[(1, "key")]).is_empty());
}

#[test]
fn the_name_heuristic_and_the_list_pick_secrets() {
    assert!(is_secret_name("aes_key", &[]));
    assert!(is_secret_name("PRIV_BUF", &[]));
    assert!(is_secret_name("nonce", &[]));
    assert!(is_secret_name("secret_len", &[]));
    assert!(!is_secret_name("count", &[]));
    assert!(!is_secret_name("buf", &[]));
    assert!(is_secret_name("buf", &["buf".to_string()]));
    assert!(!is_secret_name("Buf", &["buf".to_string()]));
}

#[test]
fn parse_reads_off_on_and_name_lists() {
    let (off, _) = CtCheck::parse("off").unwrap();
    assert!(!off.enabled);
    let (on, _) = CtCheck::parse("on").unwrap();
    assert!(on.enabled && on.names.is_empty());
    let (named, _) = CtCheck::parse("iv, Session_Token").unwrap();
    assert!(named.enabled);
    assert_eq!(
        named.names,
        vec!["iv".to_string(), "Session_Token".to_string()]
    );
    assert!(CtCheck::parse("bad name").is_err());
}
