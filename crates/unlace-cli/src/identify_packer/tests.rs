use super::*;

#[test]
fn entropy_is_zero_for_uniform_and_eight_for_full_spread() {
    assert_eq!(shannon_entropy(&[]), 0.0);
    assert_eq!(shannon_entropy(&[0u8; 100]), 0.0);
    let all: Vec<u8> = (0..=255).collect();
    assert!((shannon_entropy(&all) - 8.0).abs() < 1e-9);
}

#[test]
fn upx_section_name_wins_and_unknown_names_do_not_match() {
    let names = vec![".text".to_string(), "UPX1".to_string()];
    assert_eq!(detect_packer(&names), Some("UPX"));
    let plain = vec![".text".to_string(), ".data".to_string()];
    assert_eq!(detect_packer(&plain), None);
}

#[test]
fn no_signal_yields_not_packed_hypothesis() {
    let h = rank_hypotheses(None, true, true, false, 0, 0);
    assert_eq!(h.len(), 1);
    assert!(h[0].contains("likely not packed"));
}

#[test]
fn tls_callbacks_add_a_hypothesis() {
    let h = rank_hypotheses(None, true, true, false, 0, 2);
    assert!(h.iter().any(|x| x.contains("2 TLS callback(s)")), "{h:?}");
}

#[test]
fn detected_packer_ranks_first() {
    let h = rank_hypotheses(Some("UPX"), true, false, false, 1, 0);
    assert!(h[0].contains("UPX"));
    assert!(
        h.iter()
            .any(|x| x.contains("Entry point is not in a .text"))
    );
    assert!(h.iter().any(|x| x.contains("high-entropy")));
}

#[test]
fn llm_prompt_names_the_packer_and_forbids_execution() {
    let hyp = vec!["Packed with UPX (section-name signature match), high confidence".to_string()];
    let prompt = build_llm_prompt(Some("UPX"), "x86_64", &hyp, &[]);
    assert!(prompt.contains("Packer signature: UPX"), "{prompt}");
    assert!(prompt.contains("(1) Packed with UPX"), "{prompt}");
    assert!(prompt.contains("Goal:"));
    assert!(prompt.contains("Do NOT execute"));
}

#[test]
fn llm_prompt_without_a_signature_says_none_detected() {
    let prompt = build_llm_prompt(None, "aarch64", &[], &[]);
    assert!(prompt.contains("none detected"), "{prompt}");
}
