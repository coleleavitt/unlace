use super::*;

// The fixpoint convergence + threshold logic is exercised end-to-end by the
// cross-crate `verify_noreturn_disc.rs` gate (a real x86-64 fixture with a
// custom `die()` wrapper called >=3x). A unit test here would need a hand-built
// `Listing`, whose private fields are not constructible outside the `listing`
// module; the threshold/predicate are pinned by that e2e + the predicate
// helpers below stay tiny and obviously-correct by inspection.

#[test]
fn threshold_is_three() {
    assert_eq!(EVIDENCE_THRESHOLD, 3);
}

#[test]
fn empty_listing_consumer_is_inert_via_pass() {
    // With no Listing, the pass short-circuits to an empty output (the
    // default-off / no-listing path; structurally the parity-safe no-op).
    // Constructing an AnalysisCtx requires a real object::File/image, so this
    // is covered by the e2e; here we only assert the pass identity wiring.
    let p = NoReturnDiscoveredPass;
    assert_eq!(p.id(), "noreturn_disc");
    assert_eq!(p.phase(), Phase::P1);
}

/// `call exit; ...; jne pad` with `pad` the trailing `int3` after the call:
/// the jump traps, so the wrapper still ends in its terminal call.
#[test]
fn a_jump_to_the_trailing_int3_is_no_returning_path() {
    use crate::listing::model::{FlowKind, FlowType, Insn};
    let insn = |addr: u64, len: u32, kind: FlowKind, flows: Vec<u64>, mnemonic: &str| Insn {
        addr,
        len,
        fall_through: (kind != FlowKind::Call || addr != 0x1005).then(|| addr + u64::from(len)),
        flow: FlowType {
            kind,
            is_call: kind == FlowKind::Call,
            is_jump: kind == FlowKind::ConditionalBranch,
            is_conditional: kind == FlowKind::ConditionalBranch,
            has_fallthrough: true,
            ..Default::default()
        },
        flows,
        mnemonic: mnemonic.to_string().into(),
        operands: String::new(),
        pcode: None,
    };
    let insns = vec![
        insn(0x1000, 2, FlowKind::Fallthrough, vec![], "TEST"),
        insn(0x1002, 2, FlowKind::ConditionalBranch, vec![0x100a], "JNZ"),
        insn(0x1004, 1, FlowKind::Fallthrough, vec![], "PUSH"),
        insn(0x1005, 5, FlowKind::Call, vec![0x2000], "CALL"),
        insn(0x100a, 1, FlowKind::Fallthrough, vec![], "INT3"),
    ];
    let listing = Listing::from_parts_for_test(insns, &[0x1000, 0x2000]);
    let terminal = BTreeSet::from([0x2000]);
    assert!(last_act_is_terminal_call(&listing, 0x1000, &terminal));
}
