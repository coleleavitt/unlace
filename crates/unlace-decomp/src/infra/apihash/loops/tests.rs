use super::super::HashAlgo;
use super::*;

fn block(id: u32, succ: &[u32], ops: Vec<HashOp>) -> HashBlock {
    HashBlock {
        id: HashBlockId(id),
        successors: succ.iter().map(|&s| HashBlockId(s)).collect(),
        ops,
    }
}

fn cfg(blocks: Vec<HashBlock>) -> HashCfg {
    HashCfg {
        entry: HashBlockId(0),
        blocks,
    }
}

fn rotate_ops() -> Vec<HashOp> {
    vec![HashOp::ShiftRight, HashOp::ShiftLeft, HashOp::Or]
}

#[test]
fn ror13_rotate_in_self_loop_is_found() {
    let graph = cfg(vec![
        block(0, &[1], vec![]),
        block(1, &[1, 2], rotate_ops()),
        block(2, &[], vec![]),
    ]);
    assert_eq!(
        recognize_api_hash_loops(&graph),
        vec![ApiHashFinding {
            loop_header: HashBlockId(1),
            algo_hint: HashAlgo::Ror13,
        }]
    );
}

#[test]
fn multiply_by_33_in_self_loop_is_djb2() {
    let graph = cfg(vec![
        block(0, &[1], vec![]),
        block(1, &[1, 2], vec![HashOp::Mul { constant: Some(33) }]),
        block(2, &[], vec![]),
    ]);
    assert_eq!(
        recognize_api_hash_loops(&graph),
        vec![ApiHashFinding {
            loop_header: HashBlockId(1),
            algo_hint: HashAlgo::Djb2,
        }]
    );
}

#[test]
fn multiply_by_33_wins_over_rotate() {
    let mut ops = rotate_ops();
    ops.push(HashOp::Mul { constant: Some(33) });
    let graph = cfg(vec![
        block(0, &[1], vec![]),
        block(1, &[1, 2], ops),
        block(2, &[], vec![]),
    ]);
    let findings = recognize_api_hash_loops(&graph);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].algo_hint, HashAlgo::Djb2);
}

#[test]
fn other_multiplier_or_unknown_operand_is_not_a_hash() {
    for mul in [
        HashOp::Mul { constant: Some(34) },
        HashOp::Mul { constant: None },
    ] {
        let graph = cfg(vec![
            block(0, &[1], vec![]),
            block(1, &[1, 2], vec![mul]),
            block(2, &[], vec![]),
        ]);
        assert!(recognize_api_hash_loops(&graph).is_empty());
    }
}

#[test]
fn rotate_outside_a_loop_is_not_a_hash_loop() {
    let graph = cfg(vec![block(0, &[1], vec![]), block(1, &[], rotate_ops())]);
    assert!(recognize_api_hash_loops(&graph).is_empty());
}

#[test]
fn rotate_split_across_blocks_is_not_recognized() {
    // Only the header block's own operations are inspected, so the shift
    // in block 1 and the shift-left and or in block 2 do not combine.
    let graph = cfg(vec![
        block(0, &[1], vec![]),
        block(1, &[2], vec![HashOp::ShiftRight]),
        block(2, &[1, 3], vec![HashOp::ShiftLeft, HashOp::Or]),
        block(3, &[], vec![]),
    ]);
    assert!(recognize_api_hash_loops(&graph).is_empty());
}

#[test]
fn cycle_without_dominating_header_is_not_a_natural_loop() {
    // 0 -> 1 <-> 2 with a second entry into the cycle: neither 1 nor 2
    // dominates the other, so neither is a loop header.
    let graph = cfg(vec![
        block(0, &[1, 2], vec![]),
        block(1, &[2], rotate_ops()),
        block(2, &[1], rotate_ops()),
    ]);
    assert!(recognize_api_hash_loops(&graph).is_empty());
}

#[test]
fn unreachable_loop_is_ignored() {
    let graph = cfg(vec![
        block(0, &[], vec![]),
        block(5, &[5], vec![HashOp::Mul { constant: Some(33) }]),
    ]);
    assert!(recognize_api_hash_loops(&graph).is_empty());
}

#[test]
fn findings_come_back_in_header_order() {
    let graph = cfg(vec![
        block(0, &[1], vec![]),
        block(1, &[1, 3], rotate_ops()),
        block(3, &[3, 4], vec![HashOp::Mul { constant: Some(33) }]),
        block(4, &[], vec![]),
    ]);
    let headers: Vec<HashBlockId> = recognize_api_hash_loops(&graph)
        .into_iter()
        .map(|f| f.loop_header)
        .collect();
    assert_eq!(headers, vec![HashBlockId(1), HashBlockId(3)]);
}

#[test]
fn shift_right_beside_the_crc_polynomial_is_crc32() {
    for polynomial_op in [
        HashOp::Xor {
            constant: Some(0xEDB8_8320),
        },
        HashOp::And {
            constant: Some(0xEDB8_8320),
        },
    ] {
        let graph = cfg(vec![
            block(0, &[1], vec![]),
            block(1, &[1, 2], vec![HashOp::ShiftRight, polynomial_op]),
            block(2, &[], vec![]),
        ]);
        assert_eq!(
            recognize_api_hash_loops(&graph),
            vec![ApiHashFinding {
                loop_header: HashBlockId(1),
                algo_hint: HashAlgo::Crc32,
            }]
        );
    }
}

#[test]
fn an_xor_with_another_constant_or_no_shift_is_not_crc32() {
    for ops in [
        vec![
            HashOp::ShiftRight,
            HashOp::Xor {
                constant: Some(0x1234_5678),
            },
        ],
        vec![HashOp::ShiftRight, HashOp::Xor { constant: None }],
        vec![HashOp::Xor {
            constant: Some(0xEDB8_8320),
        }],
    ] {
        let graph = cfg(vec![
            block(0, &[1], vec![]),
            block(1, &[1, 2], ops),
            block(2, &[], vec![]),
        ]);
        assert!(recognize_api_hash_loops(&graph).is_empty());
    }
}

#[test]
fn the_crc_polynomial_outside_a_loop_is_not_reported() {
    let graph = cfg(vec![
        block(0, &[1], vec![]),
        block(
            1,
            &[],
            vec![
                HashOp::ShiftRight,
                HashOp::Xor {
                    constant: Some(0xEDB8_8320),
                },
            ],
        ),
    ]);
    assert!(recognize_api_hash_loops(&graph).is_empty());
}
