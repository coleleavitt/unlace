//! Unit tests for the `passthrough` option surface and the decisions the module
//! makes without a function in front of it: which ranges a claim covers
//! ([`overlaps_claim`]), which forwarded registers extend a
//! settled argument list ([`extension`]), and the width a callee's body says it
//! consumes ([`crate::calleedeadarg::CalleeEntryDead::live_input_width`]).
//! The end-to-end behaviour is
//! `tests/cli/passthrough-gives-a-forwarding-function-its-parameter.json` and
//! its option-off arm.

use super::*;
use crate::passthrough::FuncdataPassthroughExt;

use crate::calleedeadarg::CalleeEntryDead;
use std::rc::Rc;
use unlace_base::space::{AddrSpace, spacetype};

const REG: int4 = 3;
const RDI: u64 = 0x38;
const RAX: u64 = 0x0;

fn reg_space() -> Rc<AddrSpace> {
    Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "register",
        false,
        8,
        1,
        REG,
        0,
        0,
        0,
    ))
}

fn ram_space() -> Rc<AddrSpace> {
    Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "ram",
        false,
        8,
        1,
        1,
        0,
        0,
        0,
    ))
}

fn op(n: u64) -> OpId {
    slotmap::KeyData::from_ffi((1u64 << 32) | n).into()
}

fn claim(sp: &Rc<AddrSpace>, off: u64, size: int4, args: &[u64], rets: &[u64]) -> PassThroughClaim {
    PassThroughClaim {
        body_touches: false,
        beside_own: false,
        addr: Address::new(Rc::clone(sp), off),
        size,
        arg_owners: args.iter().map(|&n| op(n)).collect(),
        ret_owners: rets.iter().map(|&n| op(n)).collect(),
    }
}

#[test]
fn late_linking_preserves_existing_forwarded_register_claims() {
    use crate::context::ArchContext;
    use unlace_base::space::{AddrSpaceManager, ConstantSpace, UniqueSpace};

    let mut manage = AddrSpaceManager::new();
    manage.insert_space(Rc::new(ConstantSpace::new())).unwrap();
    manage
        .insert_space(Rc::new(UniqueSpace::new(2, 0, false)))
        .unwrap();
    let ram = ram_space();
    let reg = reg_space();
    manage.insert_space(Rc::clone(&ram)).unwrap();
    manage.insert_space(Rc::clone(&reg)).unwrap();
    let mut arch = ArchContext::new(manage);
    arch.unlace_options
        .set(crate::passthrough::PassThrough(true));
    let mut data = Funcdata::new(
        "f",
        "f",
        Rc::new(arch),
        Address::new(ram, 0x1000),
        0x10000000,
        0,
    )
    .unwrap();
    data.unlace_set_passthrough_claims(vec![claim(&reg, RDI, 8, &[1], &[])]);
    claim_untouched_registers_late(&mut data);
    let claims = data.unlace_passthrough_claims();
    assert_eq!(claims.len(), 1);
    assert_eq!(claims[0].arg_owners, vec![op(1)]);
    claim_untouched_registers_late(&mut data);
    assert_eq!(data.unlace_passthrough_claims().len(), 1);
}

#[test]
fn option_parses_on_and_off_and_rejects_anything_else() {
    assert!(OptionPassThrough.apply("on").unwrap().0);
    assert!(!OptionPassThrough.apply("off").unwrap().0);
    assert!(OptionPassThrough.apply("args").is_err());
    assert_eq!(OptionPassThrough::NAME, "passthrough");
}

#[test]
fn no_claim_overlaps_nothing() {
    let sp = reg_space();
    let a = Address::new(Rc::clone(&sp), RDI);
    assert!(!overlaps_claim(&[], &a, 8));
}

#[test]
fn a_claim_covers_every_overlapping_width_and_nothing_beside_it() {
    let sp = reg_space();
    let claims = [claim(&sp, RDI, 4, &[1], &[])];
    let rdi = Address::new(Rc::clone(&sp), RDI);
    let rsi = Address::new(Rc::clone(&sp), 0x30);
    assert!(
        overlaps_claim(&claims, &rdi, 8),
        "rdi overlaps a claimed edi"
    );
    assert!(overlaps_claim(&claims, &rdi, 1), "and so does dil");
    assert!(!overlaps_claim(&claims, &rsi, 8), "rsi does not");
    let ram = Address::new(ram_space(), RDI);
    assert!(
        !overlaps_claim(&claims, &ram, 8),
        "the same offset in another space does not"
    );
}

#[test]
fn a_return_claim_covers_the_return_register() {
    let sp = reg_space();
    let claims = [claim(&sp, RAX, 8, &[], &[7])];
    let rax = Address::new(Rc::clone(&sp), RAX);
    assert!(
        overlaps_claim(&claims, &rax, 8),
        "the RETURN trial is the pass's own"
    );
    assert!(overlaps_claim(&claims, &rax, 4), "eax too");
}

#[test]
fn a_return_claim_the_body_touches_leaves_call_site_trials_to_scoring() {
    let sp = reg_space();
    let r0 = Address::new(Rc::clone(&sp), RAX);
    let mut touched = claim(&sp, RAX, 4, &[], &[7]);
    touched.body_touches = true;
    assert!(
        !holds_trials(&[touched.clone()], &r0, 4),
        "the option-off run has these trials too"
    );
    assert!(
        holds_trials(&[claim(&sp, RAX, 4, &[], &[7])], &r0, 4),
        "an untouched return register is the claim's alone"
    );
    touched.arg_owners.push(op(1));
    assert!(
        holds_trials(&[touched], &r0, 4),
        "a forwarded argument always holds its trials"
    );
}

fn facts(reads: Vec<(int4, u64, int4)>) -> CalleeEntryDead {
    CalleeEntryDead::from_parts(REG, reads, vec![vec![]], true)
}

#[test]
fn the_width_is_what_the_callee_body_reads() {
    let sp = reg_space();
    let rdi = Address::new(Rc::clone(&sp), RDI);
    assert_eq!(
        facts(vec![(REG, RDI, 4)]).live_input_width(&rdi, 8),
        Some(4),
        "mov %edi,..: an int"
    );
    assert_eq!(
        facts(vec![(REG, RDI, 8)]).live_input_width(&rdi, 8),
        Some(8),
        "movzbl (%rdi): a pointer"
    );
    assert_eq!(
        facts(vec![(REG, RDI, 1), (REG, RDI, 4)]).live_input_width(&rdi, 8),
        Some(4),
        "the widest read decides"
    );
}

#[test]
fn no_width_without_a_low_justified_read() {
    let sp = reg_space();
    let rdi = Address::new(Rc::clone(&sp), RDI);
    assert_eq!(
        facts(vec![]).live_input_width(&rdi, 8),
        None,
        "nothing read"
    );
    assert_eq!(
        facts(vec![(REG, 0x30, 8)]).live_input_width(&rdi, 8),
        None,
        "another register read"
    );
    assert_eq!(
        facts(vec![(REG, RDI + 1, 1)]).live_input_width(&rdi, 8),
        None,
        "a read above the low byte"
    );
    let incomplete = CalleeEntryDead::from_parts(REG, vec![(REG, RDI, 8)], vec![vec![]], false);
    assert_eq!(
        incomplete.live_input_width(&rdi, 8),
        None,
        "an incomplete walk proves nothing"
    );
}

const RSI: u64 = 0x30;
const RDX: u64 = 0x10;

fn regs(sp: &Rc<AddrSpace>, offs: &[u64]) -> Vec<Address> {
    offs.iter()
        .map(|&o| Address::new(Rc::clone(sp), o))
        .collect()
}

#[test]
fn an_empty_list_takes_the_forwarded_first_parameter() {
    let sp = reg_space();
    let got = extension(&[], &regs(&sp, &[RDI]), &regs(&sp, &[RDI]));
    assert_eq!(got, vec![0], "gzip_base_name: jmp last_component");
}

#[test]
fn a_settled_list_is_extended_along_the_stated_order() {
    let sp = reg_space();
    let stated = regs(&sp, &[RDI, RSI, RDX]);
    assert_eq!(
        extension(&regs(&sp, &[RDI]), &stated, &regs(&sp, &[RDX, RSI])),
        vec![1, 0]
    );
    assert_eq!(
        extension(&regs(&sp, &[RDI, RSI]), &stated, &regs(&sp, &[RDX])),
        vec![0],
        "only what follows the settled list"
    );
}

#[test]
fn the_extension_stops_at_the_first_register_not_forwarded() {
    let sp = reg_space();
    let stated = regs(&sp, &[RDI, RSI, RDX]);
    assert!(
        extension(&[], &stated, &regs(&sp, &[RSI])).is_empty(),
        "rdi is not forwarded: rsi would be misplaced"
    );
    assert_eq!(
        extension(&[], &stated, &regs(&sp, &[RDI, RDX])),
        vec![0],
        "rsi is not forwarded: stop before rdx"
    );
}

#[test]
fn a_list_that_already_covers_or_contradicts_the_stated_one_is_left_alone() {
    let sp = reg_space();
    let stated = regs(&sp, &[RDI, RSI]);
    assert!(
        extension(&regs(&sp, &[RDI, RSI]), &stated, &regs(&sp, &[RDI, RSI])).is_empty(),
        "sysinttostr after the sibling rescue"
    );
    assert!(
        extension(&regs(&sp, &[RDI, RSI, RDX]), &stated, &regs(&sp, &[RDX])).is_empty(),
        "longer than stated"
    );
    assert!(
        extension(&regs(&sp, &[RSI]), &stated, &regs(&sp, &[RSI])).is_empty(),
        "not a leading run"
    );
}

/// A call that already passes an ARM pair `r1:r0` as one 8-byte argument holds
/// two places of the stated list `r0, r1, r2`, so the extension goes on at `r2`,
/// not at the pair's second register; a single word of the pair is one place.
#[test]
fn a_pair_in_the_call_s_list_holds_two_places_of_the_stated_list() {
    let sp = reg_space();
    let r = |off: u64| Address::new(Rc::clone(&sp), off);
    let pairs = vec![(r(0x20), 8)];
    let stated = vec![r(0x20), r(0x24), r(0x28)];
    let whole = list_positions(&[(r(0x20), 8)], &pairs);
    assert_eq!(whole, vec![r(0x20), r(0x24)]);
    assert_eq!(extension(&whole, &stated, &[r(0x24), r(0x28)]), vec![1]);
    let word = list_positions(&[(r(0x20), 4)], &pairs);
    assert_eq!(word, vec![r(0x20)]);
    assert_eq!(pair_size(&pairs, &r(0x20)), Some(8));
    assert_eq!(pair_size(&pairs, &r(0x24)), None);
}

#[test]
fn a_declared_input_in_a_return_register_is_no_return_only_register() {
    use unlace_base::space::{AddrSpace, spacetype};
    let reg = std::rc::Rc::new(AddrSpace::new(
        spacetype::IPTR_PROCESSOR,
        "register",
        false,
        8,
        1,
        1,
        0,
        0,
        0,
    ));
    let rax = Address::new(std::rc::Rc::clone(&reg), 0);
    let eax_param = [(rax.clone(), 4)];
    let rdi_param = [(Address::new(reg, 0x38), 8)];
    assert!(super::declares_input(&eax_param, &rax, 8));
    assert!(!super::declares_input(&rdi_param, &rax, 8));
}

/// `if (c) { v = 5; g(); f(v); } else { h(); }`: the call in the block between
/// the branch and `f` is on `f`'s own path, so `v` is not set for another one.
#[test]
fn a_call_on_the_calls_own_path_does_not_make_the_value_caller_state() {
    use crate::funcdata_spacebase::spacebase_fixtures::{build_fd, reg_addr};
    let mut fd = build_fd();
    let root = fd.bblocks_root_pub();
    let [db, mid, cb, alt] = [0; 4].map(|_| fd.bblocks_mut().new_block_basic(root));
    fd.bblocks_mut().add_edge(db, mid);
    fd.bblocks_mut().add_edge(db, alt);
    fd.bblocks_mut().add_edge(mid, cb);
    let mut pc = 0x1100;
    let mut emit = |fd: &mut Funcdata, bl, code, inputs: &[VarnodeId], out: bool| {
        pc += 4;
        let op = fd.new_op(inputs.len() as int4, reg_addr(fd, pc));
        fd.op_set_opcode_code(op, code);
        for (slot, &vn) in inputs.iter().enumerate() {
            fd.op_set_input(op, vn, slot as int4).unwrap();
        }
        let out = out.then(|| fd.new_unique_out(8, op).unwrap());
        fd.op_insert(op, bl, None);
        (op, out)
    };
    let five = fd.new_constant(8, 5);
    let (_, v) = emit(&mut fd, db, OpCode::CPUI_COPY, &[five], true);
    let v = v.unwrap();
    let (dest, cond) = (fd.new_constant(8, 0), fd.new_constant(1, 1));
    emit(&mut fd, db, OpCode::CPUI_CBRANCH, &[dest, cond], false);
    let g = fd.new_constant(8, 0x2000);
    emit(&mut fd, mid, OpCode::CPUI_CALL, &[g], false);
    let f = fd.new_constant(8, 0x3000);
    let (call, _) = emit(&mut fd, cb, OpCode::CPUI_CALL, &[f, v], false);
    assert!(!set_before_branch(&fd, call, v));
    let h = fd.new_constant(8, 0x4000);
    emit(&mut fd, alt, OpCode::CPUI_CALL, &[h], false);
    assert!(set_before_branch(&fd, call, v));
}
