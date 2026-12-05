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

/// The blocks that stand for one arm of a test: an arm that is a list opening with an `if`
/// is its items, so the next test of the chain can start at that `if`.
fn arm_blocks(fd: &Funcdata, arm: BlockId) -> Vec<BlockId> {
    let sb = fd.sblocks_ref();
    if sb.block(arm).get_type() != BlockType::Ls {
        return vec![arm];
    }
    let list = sb.block(arm).get_list();
    if list
        .first()
        .is_some_and(|&b| sb.block(b).get_type() == BlockType::If)
    {
        list.to_vec()
    } else {
        vec![arm]
    }
}

/// Does control leave the function at the end of `blocks`?
fn ends_function(fd: &Funcdata, blocks: &[BlockId]) -> bool {
    blocks
        .last()
        .is_some_and(|&b| fd.sblocks_ref().block(b).size_out() == 0)
}

/// The selector test `blk` is, with `rest` the blocks that follow it in its list:
/// `(value, eq_arm, ne_arm)`, the arm entered when `eh_selector() == value` and the arm
/// entered otherwise. The test's condition block may hold only the selector read, copies,
/// negations, the compare and the branch. An `if` with an `else` has the two arms as its
/// children and nothing after it; an `if` without one has a body that ends the function, and
/// the blocks after it are the other arm.
fn selector_test(
    fd: &Funcdata,
    blk: BlockId,
    rest: &[BlockId],
) -> Option<(i64, Vec<BlockId>, Vec<BlockId>)> {
    let sb = fd.sblocks_ref();
    let ifb = sb.block(blk);
    if ifb.get_type() != BlockType::If {
        return None;
    }
    let (a1, a2): (Vec<BlockId>, Vec<BlockId>) = match ifb.get_size() {
        3 if rest.is_empty() => (vec![ifb.get_block(1)], vec![ifb.get_block(2)]),
        2 if !rest.is_empty() && sb.block(ifb.get_block(1)).size_out() == 0 => {
            (vec![ifb.get_block(1)], rest.to_vec())
        }
        _ => return None,
    };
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
    let front = |arm: &[BlockId]| {
        sb.get_front_leaf(*arm.first()?)
            .and_then(|l| sb.block(l).get_copy())
    };
    let (z_true, z_false) = if front(&a1) == Some(target) {
        (a1, a2)
    } else if front(&a2) == Some(target) {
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
    split_chain(fd, pad, setup, vec![cur], setup_cond, false)
}

/// What [`split_pad_leaf`] found.
pub struct PadLeafSplit {
    /// The catch arms.
    pub arms: Vec<CatchArm>,
    /// The leaf whose statements each arm repeats first.
    pub setup: Option<BlockId>,
    /// The `if` that holds the first test: the printer must not print it after the catches.
    pub top: BlockId,
    /// The blocks after `top` in its list, which the arms took over: not printed again.
    pub consumed: Vec<BlockId>,
}

/// The handler of a landing pad whose first selector test is the branch of the pad's own leaf.
/// At `-O2` the pad's exception read and its first compare share one leaf, which the structurer
/// makes the last block of the condition list of the `if` that holds the selector tests; the
/// `try` prints that list, so the handler [`split`] sees is the leaf alone. The `if` has an
/// `else`, or its body ends the function and the blocks after it in its list are the other arm
/// (`if (sel != 1) { ...; return } <arm for 1>`). Declines unless every arm ends the function,
/// so that nothing is left to fall into after the tests.
pub fn split_pad_leaf(fd: &Funcdata, pad: u64, leaf: BlockId) -> Option<PadLeafSplit> {
    let sb = fd.sblocks_ref();
    if std::env::var_os("UNLACE_CATCHSPLIT_DEBUG").is_some() {
        let up = |b: BlockId| sb.block(b).get_parent();
        let ty = |b: Option<BlockId>| {
            b.map(|b| format!("{:?}/{}", sb.block(b).get_type(), sb.block(b).get_size()))
        };
        let l1 = up(leaf);
        let l2 = l1.and_then(up);
        let l3 = l2.and_then(up);
        eprintln!(
            "pad leaf parents: {:?} {:?} {:?} {:?}",
            ty(Some(leaf)),
            ty(l1),
            ty(l2),
            ty(l3)
        );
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
    if sb.block(top).get_type() != BlockType::If || sb.block(top).get_block(0) != list {
        return None;
    }
    let consumed: Vec<BlockId> = if sb.block(top).get_size() == 2 {
        let outer = sb.block(top).get_parent()?;
        if sb.block(outer).get_type() != BlockType::Ls {
            return None;
        }
        let items = sb.block(outer).get_list();
        let at = items.iter().position(|&b| b == top)?;
        items[at + 1..].to_vec()
    } else {
        Vec::new()
    };
    let mut start = vec![top];
    start.extend(consumed.iter().copied());
    let (arms, setup) = split_chain(
        fd,
        pad,
        Vec::new(),
        start,
        Some(leaf).filter(|&l| block_reads_exception(fd, l)),
        true,
    )?;
    Some(PadLeafSplit {
        arms,
        setup,
        top,
        consumed,
    })
}

/// The arms of the selector-test chain that starts at the blocks `seq`, after `setup` blocks
/// each arm repeats and with `setup_cond` as the exception read each arm repeats first.
/// `must_exit` requires every arm to end the function.
fn split_chain(
    fd: &Funcdata,
    pad: u64,
    setup: Vec<BlockId>,
    mut seq: Vec<BlockId>,
    setup_cond: Option<BlockId>,
    must_exit: bool,
) -> Option<(Vec<CatchArm>, Option<BlockId>)> {
    let sb = fd.sblocks_ref();
    let mut tests: Vec<(i64, Vec<BlockId>)> = Vec::new();
    while let Some(&first) = seq.first()
        && sb.block(first).get_type() == BlockType::If
    {
        let Some((k, eq, ne)) = selector_test(fd, first, &seq[1..]) else {
            break;
        };
        tests.push((k, eq));
        seq = if ne.len() == 1 {
            arm_blocks(fd, ne[0])
        } else {
            ne
        };
        if tests.len() > 64 {
            return None;
        }
    }
    if tests.is_empty() || seq.iter().any(|&b| reads_selector(fd, b)) {
        return None;
    }
    if tests
        .iter()
        .any(|(_, body)| body.iter().any(|&b| reads_selector(fd, b)))
    {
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
        && (!ends_function(fd, &seq) || tests.iter().any(|(_, body)| !ends_function(fd, body)))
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
        blocks.extend(body.iter().copied());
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
    blocks.extend(seq);
    arms.push(CatchArm {
        header: "catch (...)".to_string(),
        blocks,
    });
    Some((arms, setup_cond))
}
