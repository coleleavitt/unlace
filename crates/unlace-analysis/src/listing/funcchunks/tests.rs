use super::*;
use crate::listing::model::{FlowKind, FlowType, Insn};

fn insn(addr: u64, kind: FlowKind, flows: Vec<u64>) -> Insn {
    sized(addr, 4, kind, flows)
}

fn sized(addr: u64, len: u32, kind: FlowKind, flows: Vec<u64>) -> Insn {
    let terminal = matches!(
        kind,
        FlowKind::Return | FlowKind::UnconditionalBranch | FlowKind::ComputedJump
    );
    Insn {
        addr,
        len,
        fall_through: (!terminal).then(|| addr + u64::from(len)),
        flow: FlowType {
            kind,
            is_call: matches!(kind, FlowKind::Call | FlowKind::ComputedCall),
            is_jump: matches!(
                kind,
                FlowKind::UnconditionalBranch
                    | FlowKind::ConditionalBranch
                    | FlowKind::ComputedJump
            ),
            is_terminal: kind == FlowKind::Return,
            is_conditional: kind == FlowKind::ConditionalBranch,
            has_fallthrough: !terminal,
            ..Default::default()
        },
        flows,
        mnemonic: "".into(),
        operands: String::new(),
        pcode: None,
    }
}

/// f@0x100 and g@0x200 both jump into the shared tail at 0x300, which
/// returns; f also calls h@0x400, which must not join f's body.
fn listing() -> Listing {
    use FlowKind::*;
    let insns = vec![
        insn(0x100, Call, vec![0x400]),
        insn(0x104, ConditionalBranch, vec![0x300]),
        insn(0x108, Return, vec![]),
        insn(0x200, Fallthrough, vec![]),
        insn(0x204, UnconditionalBranch, vec![0x300]),
        insn(0x300, Fallthrough, vec![]),
        insn(0x304, Return, vec![]),
        insn(0x400, Return, vec![]),
    ];
    Listing::from_parts_for_test(insns, &[0x100, 0x200, 0x400])
}

#[test]
fn shared_tail_has_both_owners() {
    let m = ChunkModel::build(&listing());
    assert_eq!(m.chunks(0x100).unwrap(), &[(0x100, 0x10c), (0x300, 0x308)]);
    assert_eq!(m.chunks(0x200).unwrap(), &[(0x200, 0x208), (0x300, 0x308)]);
    assert_eq!(m.chunks(0x400).unwrap(), &[(0x400, 0x404)]);
    assert_eq!(m.owners(0x304), vec![0x100, 0x200]);
    assert_eq!(m.owners(0x104), vec![0x100]);
    assert_eq!(m.tail_count(), 2);
}

/// Padding between two runs joined into one chunk has no owner; only the
/// instructions of a body do.
#[test]
fn padding_inside_a_chunk_has_no_owner() {
    use FlowKind::*;
    let insns = vec![
        insn(0x100, UnconditionalBranch, vec![0x108]),
        insn(0x108, Return, vec![]),
    ];
    let m = ChunkModel::build(&Listing::from_parts_for_test(insns, &[0x100]));
    assert_eq!(m.chunks(0x100).unwrap(), &[(0x100, 0x10c)]);
    assert_eq!(m.owners(0x108), vec![0x100]);
    assert!(m.owners(0x104).is_empty());
}

/// A jump into the middle of an instruction gives overlapping starts; they
/// make one chunk, and the body lists each start once.
#[test]
fn overlapping_starts_make_one_chunk() {
    use FlowKind::*;
    let insns = vec![
        sized(0x100, 2, ConditionalBranch, vec![0x103]),
        sized(0x102, 4, Fallthrough, vec![]),
        sized(0x103, 1, Fallthrough, vec![]),
        sized(0x106, 1, Return, vec![]),
    ];
    let m = ChunkModel::build(&Listing::from_parts_for_test(insns, &[0x100]));
    assert_eq!(m.chunks(0x100).unwrap(), &[(0x100, 0x107)]);
    assert_eq!(m.body(0x100).unwrap(), &[0x100, 0x102, 0x103, 0x106]);
}

/// An instruction at the top of the address space ends there.
#[test]
fn an_instruction_at_the_top_of_memory_does_not_overflow() {
    let insns = vec![insn(u64::MAX - 1, FlowKind::Return, vec![])];
    let m = ChunkModel::build(&Listing::from_parts_for_test(insns, &[u64::MAX - 1]));
    assert_eq!(m.chunks(u64::MAX - 1).unwrap(), &[(u64::MAX - 1, u64::MAX)]);
}
