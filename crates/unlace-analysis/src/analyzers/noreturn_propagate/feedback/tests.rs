use std::collections::BTreeSet;

use super::*;
use crate::listing::model::{FlowType, Insn};
use crate::pass::FidMatch;

fn insn(addr: u64, fall_through: Option<u64>, flow: FlowType, flows: Vec<u64>) -> Insn {
    Insn {
        addr,
        len: 2,
        fall_through,
        flow,
        flows,
        mnemonic: "".into(),
        operands: String::new(),
        pcode: None,
    }
}

/// `0x0` loops on a syscall and never reaches a RETURN, so nothing shows it is
/// no-return; `0x10` is `call 0x0` with the next function right behind it;
/// `0x20` returns.
fn exit_wrapper_listing() -> Listing {
    let straight = FlowType {
        has_fallthrough: true,
        ..Default::default()
    };
    let jump = FlowType {
        is_jump: true,
        ..Default::default()
    };
    let call = FlowType {
        is_call: true,
        has_fallthrough: true,
        ..Default::default()
    };
    let ret = FlowType {
        is_terminal: true,
        ..Default::default()
    };
    Listing::from_parts_for_test(
        vec![
            insn(0x0, Some(0x2), straight, vec![]),
            insn(0x2, None, jump, vec![0x0]),
            insn(0x10, Some(0x12), call, vec![0x0]),
            insn(0x20, None, ret, vec![]),
        ],
        &[0x0, 0x10, 0x20],
    )
}

fn named(addr: u64, name: &str) -> (&'static str, AnalysisOutput) {
    let out = AnalysisOutput {
        fid_names: vec![FidMatch {
            addr,
            name: name.into(),
            by_signature: true,
        }],
        ..Default::default()
    };
    ("syscallwrappers", out)
}

fn concluded(addr: u64) -> (&'static str, AnalysisOutput) {
    let out = AnalysisOutput {
        noreturn: vec![NoReturnFact {
            addr,
            name: format!("sub_{addr:x}"),
        }],
        ..Default::default()
    };
    ("noreturn_propagate", out)
}

#[test]
fn a_no_return_name_on_an_unflagged_function_keeps_the_listing() {
    assert!(pending(exit_wrapper_listing(), &[named(0x0, "_exit")]).is_some());
}

#[test]
fn a_returning_name_an_unknown_address_or_a_concluded_function_does_not() {
    assert!(pending(exit_wrapper_listing(), &[named(0x0, "write")]).is_none());
    assert!(pending(exit_wrapper_listing(), &[named(0x30, "_exit")]).is_none());
    assert!(
        pending(
            exit_wrapper_listing(),
            &[named(0x0, "_exit"), concluded(0x0)]
        )
        .is_none()
    );
}

#[test]
fn only_a_flag_the_consumers_did_not_see_reopens_the_propagation() {
    let kept = pending(
        exit_wrapper_listing(),
        &[named(0x0, "_exit"), concluded(0x20)],
    )
    .expect("kept");
    assert_eq!(kept.terminals(&|_| false), None);
    assert_eq!(kept.terminals(&|entry| entry == 0x20), None);
    assert_eq!(
        kept.terminals(&|entry| entry == 0x0 || entry == 0x20),
        Some(BTreeSet::from([0x0, 0x20]))
    );
}

#[test]
fn the_flagged_leaf_concludes_its_wrapper() {
    let listing = exit_wrapper_listing();
    let propagate = |seeds: &BTreeSet<u64>| -> Vec<u64> {
        super::super::propagate_noreturn(
            &listing,
            &super::super::ErrorRecognizer::disabled(),
            &BTreeSet::new(),
            true,
            &BTreeSet::new(),
            None,
            seeds,
        )
        .into_iter()
        .map(|fact| fact.addr)
        .collect()
    };
    assert_eq!(propagate(&BTreeSet::new()), Vec::<u64>::new());
    assert_eq!(propagate(&BTreeSet::from([0x0])), vec![0x10]);
}
