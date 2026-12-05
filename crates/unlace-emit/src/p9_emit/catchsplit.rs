//! (unlace `catchsplit`) One `catch` per clause of a landing pad whose handler
//! dispatches on the selector.
//!
//! A pad with several catch clauses reaches one handler that tests `eh_selector()`
//! against each clause's selector value: `if (sel != 1) { if (sel != 2) { <catch-all> }
//! else { <Other> } } else { <MyErr> }`. C++ has one `catch` per clause, so with the option
//! on the printer splits the handler: each test's equal arm becomes the body of its
//! `catch (T)`, the arm left after the last test becomes `catch (...)`, and the setup blocks
//! before the tests (the `eh_exception()` the bodies read) go in front of each body.
//! [`split`] returns `None` for anything it does not recognise cleanly (a test whose
//! selector is not a catch clause of the pad's table, a selector read left in a body, a
//! pad without a catch-all), and the printer keeps the one merged `catch (A | B | ...)`.

use unlace_num::opcodes::OpCode;

use crate::block::BlockType;
use crate::context::{BlockId, OpId, VarnodeId};
use crate::funcdata::Funcdata;
use crate::itaniumeh::EhClause;

/// One `catch` of a split handler: its header, and the blocks its braces hold (setup
/// blocks first, then the clause's body).
#[derive(Clone, Debug)]
pub struct CatchArm {
    pub header: String,
    pub blocks: Vec<BlockId>,
}

crate::unlace_flag!(
    /// (unlace) Print a landing pad's handler as one `catch` per clause, split on the
    /// selector tests (option `catchsplit`).
    CatchSplit,
    "catchsplit",
    "one catch per clause of a landing pad",
    unset: false,
    shipped: false
);

/// The op that defines `vn`, looking through COPYs.
fn defining_op(fd: &Funcdata, mut vn: VarnodeId) -> Option<OpId> {
    for _ in 0..4 {
        let d = fd
            .vbank()
            .get(vn)
            .filter(|v| v.is_written())
            .and_then(|v| v.get_def())?;
        let o = fd.obank().get(d)?;
        if o.code() != OpCode::CPUI_COPY {
            return Some(d);
        }
        vn = o.get_in(0)?;
    }
    None
}

/// `eh_selector()`: a CALLOTHER of the selector user op.
fn is_selector_call(fd: &Funcdata, op: OpId) -> bool {
    fd.obank().get(op).is_some_and(|o| {
        o.code() == OpCode::CPUI_CALLOTHER
            && o.get_in(0)
                .and_then(|v| fd.vbank().get(v))
                .is_some_and(|v| {
                    v.is_constant() && v.get_offset() == crate::userop::BUILTIN_EH_SELECTOR as u64
                })
    })
}

/// `eh_exception()`: a CALLOTHER of the exception user op.
fn is_exception_call(fd: &Funcdata, op: OpId) -> bool {
    fd.obank().get(op).is_some_and(|o| {
        o.code() == OpCode::CPUI_CALLOTHER
            && o.get_in(0)
                .and_then(|v| fd.vbank().get(v))
                .is_some_and(|v| {
                    v.is_constant() && v.get_offset() == crate::userop::BUILTIN_EH_EXCEPTION as u64
                })
    })
}

/// Does the condition block `blk` read `eh_exception()`? Such a block is the pad's own
/// first block: its exception-register read is the setup each catch repeats.
fn block_reads_exception(fd: &Funcdata, blk: BlockId) -> bool {
    let sb = fd.sblocks_ref();
    let Some(bb) = sb.block(blk).get_copy() else {
        return false;
    };
    let mut cur = fd.bb_op_head(bb);
    while let Some(op) = cur {
        if is_exception_call(fd, op) {
            return true;
        }
        cur = fd.bb_op_next(op);
    }
    false
}

/// Debug aid (`UNLACE_CATCHSPLIT_DEBUG`): the handler's block tree with each leaf's op codes.
fn debug_shape(fd: &Funcdata, blk: BlockId, depth: usize) {
    let sb = fd.sblocks_ref();
    let ty = sb.block(blk).get_type();
    let n = sb.block(blk).get_size();
    let mut ops = String::new();
    if let Some(bb) = sb.block(blk).get_copy() {
        let mut cur = fd.bb_op_head(bb);
        while let Some(op) = cur {
            if let Some(o) = fd.obank().get(op) {
                let tag = if is_selector_call(fd, op) {
                    "(sel)"
                } else if is_exception_call(fd, op) {
                    "(exc)"
                } else {
                    ""
                };
                ops.push_str(&format!(" {:?}{}", o.code(), tag));
            }
            cur = fd.bb_op_next(op);
        }
    }
    eprintln!(
        "{:indent$}{:?} size={} ops:{}",
        "",
        ty,
        n,
        ops,
        indent = depth * 2
    );
    if depth < 4 {
        for i in 0..n {
            debug_shape(fd, sb.block(blk).get_block(i), depth + 1);
        }
    }
}

/// Does any op under `blk` read `eh_selector()`? Blocks the printer cannot scan count as
/// reading it, so the split declines.
fn reads_selector(fd: &Funcdata, blk: BlockId) -> bool {
    let sb = fd.sblocks_ref();
    match sb.block(blk).get_type() {
        BlockType::Ls | BlockType::If => {
            (0..sb.block(blk).get_size()).any(|i| reads_selector(fd, sb.block(blk).get_block(i)))
        }
        _ => match sb.block(blk).get_copy() {
            Some(bb) => {
                let mut cur = fd.bb_op_head(bb);
                while let Some(op) = cur {
                    if is_selector_call(fd, op) {
                        return true;
                    }
                    cur = fd.bb_op_next(op);
                }
                false
            }
            None => true,
        },
    }
}

/// The selector test `blk` is: `(value, eq_arm, ne_arm)`, the arm entered when
/// `eh_selector() == value` and the arm entered otherwise. The test's condition block
/// may hold only the selector read, copies, negations, the compare and the branch.
fn selector_test(fd: &Funcdata, blk: BlockId) -> Option<(i64, BlockId, BlockId)> {
    let sb = fd.sblocks_ref();
    let ifb = sb.block(blk);
    if ifb.get_type() != BlockType::If || ifb.get_size() != 3 {
        return None;
    }
    let cond = ifb.get_block(0);
    let leaf = sb.get_exit_leaf(cond)?;
    let bb = sb.block(leaf).get_copy()?;
    let br = fd.bb_op_tail(bb)?;
    let br_op = fd.obank().get(br)?;
    if br_op.code() != OpCode::CPUI_CBRANCH {
        return None;
    }
    let mut op = fd.bb_op_head(bb);
    while let Some(id) = op {
        let o = fd.obank().get(id)?;
        let allowed = o.is_marker()
            || matches!(
                o.code(),
                OpCode::CPUI_COPY
                    | OpCode::CPUI_BOOL_NEGATE
                    | OpCode::CPUI_INT_EQUAL
                    | OpCode::CPUI_INT_NOTEQUAL
                    | OpCode::CPUI_CBRANCH
            )
            || is_selector_call(fd, id)
            || is_exception_call(fd, id);
        if !allowed {
            return None;
        }
        op = fd.bb_op_next(id);
    }
    let mut negated = false;
    let mut cur = br_op.get_in(1)?;
    let cmp = loop {
        let d = defining_op(fd, cur)?;
        let o = fd.obank().get(d)?;
        match o.code() {
            OpCode::CPUI_BOOL_NEGATE => {
                negated = !negated;
                cur = o.get_in(0)?;
            }
            OpCode::CPUI_INT_EQUAL | OpCode::CPUI_INT_NOTEQUAL => break d,
            _ => return None,
        }
    };
    let c = fd.obank().get(cmp)?;
    let eq = c.code() == OpCode::CPUI_INT_EQUAL;
    let sel_def = defining_op(fd, c.get_in(0)?)?;
    if !is_selector_call(fd, sel_def) {
        return None;
    }
    let k = fd
        .vbank()
        .get(c.get_in(1)?)
        .filter(|v| v.is_constant())
        .map(|v| v.get_offset() as i64)?;
    // The arm the branch takes when the compare is true: the true edge, or the false edge
    // under a negation (as `eh_if_arms` reads it).
    let basic = fd.bblocks_ref().block(bb);
    if basic.size_out() != 2 {
        return None;
    }
    let target = if negated {
        basic.get_false_out()
    } else {
        basic.get_true_out()
    };
    let front = |arm: BlockId| sb.get_front_leaf(arm).and_then(|l| sb.block(l).get_copy());
    let (a1, a2) = (ifb.get_block(1), ifb.get_block(2));
    let (z_true, z_false) = if front(a1) == Some(target) {
        (a1, a2)
    } else if front(a2) == Some(target) {
        (a2, a1)
    } else {
        return None;
    };
    Some(if eq {
        (k, z_true, z_false)
    } else {
        (k, z_false, z_true)
    })
}

/// The catch arms of the handler `handler` of landing pad `pad`, one per clause of the
/// pad's table entry, or `None` when the handler does not split cleanly.
pub fn split(
    fd: &Funcdata,
    pad: u64,
    handler: &[BlockId],
) -> Option<(Vec<CatchArm>, Option<BlockId>)> {
    let [top] = handler else {
        return None;
    };
    if std::env::var_os("UNLACE_CATCHSPLIT_DEBUG").is_some() {
        debug_shape(fd, *top, 0);
    }
    let sb = fd.sblocks_ref();
    let (setup, cur): (Vec<BlockId>, BlockId) = match sb.block(*top).get_type() {
        BlockType::If => (Vec::new(), *top),
        BlockType::Ls => {
            let n = sb.block(*top).get_size();
            if n < 2 {
                return None;
            }
            let setup: Vec<BlockId> = (0..n - 1).map(|i| sb.block(*top).get_block(i)).collect();
            (setup, sb.block(*top).get_block(n - 1))
        }
        _ => return None,
    };
    if setup
        .iter()
        .any(|&s| sb.block(s).get_type() == BlockType::If)
    {
        return None;
    }
    let first_if = (sb.block(cur).get_type() == BlockType::If).then_some(cur);
    let setup_cond = first_if
        .map(|f| sb.block(f).get_block(0))
        .filter(|&c| block_reads_exception(fd, c));
    split_chain(fd, pad, setup, cur, setup_cond, false)
}

/// The handler of a landing pad whose first selector test is the branch of the pad's own leaf.
/// At `-O2` the pad's exception read and its first compare share one leaf, which the structurer
/// makes the last block of the condition list of the `if` that holds every selector test; the
/// `try` prints that list, so the handler [`split`] sees is the leaf alone. Returns the catch
/// arms, the leaf (the setup each arm repeats) and the `if`, which the printer must not print
/// again after the catches. Declines unless every arm ends the function (nothing is left to
/// fall into after the `if`).
pub fn split_pad_leaf(
    fd: &Funcdata,
    pad: u64,
    leaf: BlockId,
) -> Option<(Vec<CatchArm>, Option<BlockId>, BlockId)> {
    let sb = fd.sblocks_ref();
    if std::env::var_os("UNLACE_CATCHSPLIT_DEBUG").is_some() {
        let up = |b: BlockId| sb.block(b).get_parent();
        let ty = |b: Option<BlockId>| b.map(|b| format!("{:?}/{}", sb.block(b).get_type(), sb.block(b).get_size()));
        let l1 = up(leaf);
        let l2 = l1.and_then(up);
        let l3 = l2.and_then(up);
        eprintln!("pad leaf parents: {:?} {:?} {:?} {:?}", ty(Some(leaf)), ty(l1), ty(l2), ty(l3));
    }
    if sb.block(leaf).get_type() != BlockType::Copy {
        return None;
    }
    let list = sb.block(leaf).get_parent()?;
    if sb.block(list).get_type() != BlockType::Ls || sb.block(list).get_list().last() != Some(&leaf)
    {
        return None;
    }
    let top = sb.block(list).get_parent()?;
    if sb.block(top).get_type() != BlockType::If
        || sb.block(top).get_size() != 3
        || sb.block(top).get_block(0) != list
    {
        return None;
    }
    let (arms, setup_cond) = split_chain(
        fd,
        pad,
        Vec::new(),
        top,
        Some(leaf).filter(|&l| block_reads_exception(fd, l)),
        true,
    )?;
    Some((arms, setup_cond, top))
}

/// The arms of the selector-test chain that starts at `cur`, after `setup` blocks each arm
/// repeats and with `setup_cond` as the exception read each arm repeats first. `must_exit`
/// requires every arm to end the function.
fn split_chain(
    fd: &Funcdata,
    pad: u64,
    setup: Vec<BlockId>,
    mut cur: BlockId,
    setup_cond: Option<BlockId>,
    must_exit: bool,
) -> Option<(Vec<CatchArm>, Option<BlockId>)> {
    let sb = fd.sblocks_ref();
    let mut tests: Vec<(i64, BlockId)> = Vec::new();
    while sb.block(cur).get_type() == BlockType::If {
        let Some((k, eq, ne)) = selector_test(fd, cur) else {
            break;
        };
        tests.push((k, eq));
        cur = ne;
        if tests.len() > 64 {
            return None;
        }
    }
    if tests.is_empty() || reads_selector(fd, cur) {
        return None;
    }
    if tests.iter().any(|&(_, b)| reads_selector(fd, b)) {
        return None;
    }

    // The pad's clauses by selector: typed catches, and the catch-all.
    let table = crate::itaniumeh::eh_table(fd.get_arch())?;
    let mut typed: Vec<(i64, String)> = Vec::new();
    let mut catch_all: Vec<i64> = Vec::new();
    for c in table
        .all_sites()
        .filter(|s| s.pad == pad)
        .flat_map(|s| s.clauses.iter())
    {
        match c {
            EhClause::Catch {
                selector,
                type_name: Some(t),
                ..
            } => match typed.iter().find(|(s, _)| s == selector) {
                Some((_, h)) if h != t => return None,
                Some(_) => {}
                None => typed.push((*selector, t.clone())),
            },
            EhClause::Catch { selector, .. } | EhClause::CatchAll { selector } => {
                if !catch_all.contains(selector) {
                    catch_all.push(*selector);
                }
            }
            EhClause::Cleanup | EhClause::Filter { .. } => {}
        }
    }
    if catch_all.len() != 1 || typed.iter().any(|(s, _)| catch_all.contains(s)) {
        return None;
    }
    let rest = catch_all[0];
    if must_exit
        && (sb.block(cur).size_out() != 0
            || tests.iter().any(|&(_, body)| sb.block(body).size_out() != 0))
    {
        return None;
    }

    let mut arms = Vec::new();
    let mut seen = Vec::new();
    for (k, body) in &tests {
        let (_, name) = typed.iter().find(|(s, _)| s == k)?;
        if seen.contains(k) {
            return None;
        }
        seen.push(*k);
        let mut blocks = setup.clone();
        blocks.push(*body);
        arms.push(CatchArm {
            header: format!("catch ({name})"),
            blocks,
        });
    }
    // Every typed clause must have a test, and the one left over is the catch-all.
    if typed.len() != seen.len() || seen.contains(&rest) {
        return None;
    }
    let mut blocks = setup;
    blocks.push(cur);
    arms.push(CatchArm {
        header: "catch (...)".to_string(),
        blocks,
    });
    Some((arms, setup_cond))
}
