use std::collections::BTreeSet;

use object::{Architecture, BinaryFormat};

use super::*;
use crate::flirt::flirtpat::{FuncPattern, Target};
use crate::flirt::flirtsig::build_sig;

const TARGET: Target = Target {
    architecture: Architecture::X86_64,
    format: BinaryFormat::Elf,
    little_endian: true,
};

/// A 48-byte function with no variable bytes, distinct for each `seed`.
fn func(name: &str, seed: u8) -> FuncPattern {
    FuncPattern {
        bytes: (0..48u8).map(|i| Some(seed.wrapping_add(i))).collect(),
        publics: vec![name.to_string()],
        refs: Vec::new(),
    }
}

#[test]
fn a_signature_names_every_function_it_was_built_from() {
    let patterns = [func("one", 0x10), func("two", 0x50)];
    let built = build_sig(&patterns, &BTreeSet::new(), TARGET, "x").unwrap();
    let counted = ["one".to_string(), "two".to_string()];
    let v = validate_sig(&built.bytes, &patterns, &counted, true).unwrap();
    assert_eq!((v.total, v.matched()), (2, 2));
    assert!(v.unmatched.is_empty());
}

#[test]
fn a_collision_the_signature_leaves_out_is_unmatched() {
    let patterns = [
        func("one", 0x10),
        func("twin_a", 0x90),
        func("twin_b", 0x90),
    ];
    let built = build_sig(&patterns, &BTreeSet::new(), TARGET, "x").unwrap();
    assert_eq!(built.collisions.len(), 1);
    let counted: Vec<String> = ["one", "twin_a", "twin_b"]
        .iter()
        .map(|n| n.to_string())
        .collect();
    let v = validate_sig(&built.bytes, &patterns, &counted, true).unwrap();
    assert_eq!((v.total, v.matched()), (3, 1));
    assert_eq!(v.unmatched, ["twin_a".to_string(), "twin_b".to_string()]);
}
