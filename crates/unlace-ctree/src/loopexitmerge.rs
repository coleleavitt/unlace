//! (unlace `loopexitmerge`) Merge a loop's second exit into its `break` exits.
//!
//! The shape: an infinite loop whose every `break` sits in one arm of `if (c)` and whose one
//! `goto T` sits in the other arm. The arms hold only gotos and nested ifs, so they write
//! nothing, and only a `break` leaves the loop through that `if`: after the loop `c` still
//! holds its exit value. The goto becomes a `break`, and `if (c') goto T;` is inserted right
//! after the loop, with `c' = c` when the goto is in the then arm and `c' = !c` otherwise. The
//! break path then falls through to the rest unchanged, and the goto path reaches T as before.
//!
//! ```text
//! while (1) { if (c) break; else goto T; }   =>   while (1) { if (c) break; else break; }
//! rest;                                           if (!c) goto T;
//!                                                 rest;
//! ```
//!
//! Unlike the archived unlace-struct pass this works on the finished C tree, with no SSA index:
//! the write check is structural (the arms contain no statement at all), so a condition whose
//! inputs an arm could write is never merged. Gated by option `loopexitmerge` (default off).

use crate::block::block_flags;
use crate::context::BlockId;
use crate::ctree::{CTree, ExprId, ExprKind, StmtId, StmtKind};

crate::unlace_flag!(
    /// Merge a loop's goto exit into its `break` exits (`loopexitmerge`).
    LoopExitMerge,
    "loopexitmerge",
    "Loop exit merge: a goto out of an infinite loop folds into its breaks",
    unset: false,
    shipped: false
);

/// Bound on the rewrites of one tree. Each rewrite turns one loop goto into a break, so a real
/// tree stays far below it; the bound keeps a malformed tree from looping.
const MAX_REWRITES: usize = 256;

/// One rewrite: the goto to turn into a break, and the guard to insert after its loop.
#[derive(Clone, Copy, Debug)]
struct Rewrite {
    /// The sequence that holds the loop, and the loop's index in it.
    loop_seq: StmtId,
    loop_index: usize,
    /// The goto in the loop body, and its target.
    goto: StmtId,
    target: BlockId,
    /// The branch condition and whether the goto is in its then arm.
    cond: ExprId,
    goto_on_true: bool,
}

/// Merge the loop exits of `tree` wherever the shape holds; returns the number of gotos
/// rewritten. Nothing changes when no loop has the shape.
pub fn merge_loop_exits(tree: &mut CTree) -> usize {
    let mut done = 0;
    while done < MAX_REWRITES {
        let Some(rewrite) = find_rewrite(tree) else {
            break;
        };
        apply(tree, rewrite);
        done += 1;
    }
    done
}

/// The first loop of `tree` that has the shape, in tree order.
fn find_rewrite(tree: &CTree) -> Option<Rewrite> {
    let root = tree.root()?;
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let StmtKind::Loop { body } = tree.stmt(id).kind
            && let Some(rewrite) = plan(tree, root, id, body)
        {
            return Some(rewrite);
        }
        stack.extend(tree.children(id));
    }
    None
}

/// Whether the trace of the matcher is on: `UNLACE_LOOPEXIT_TRACE` set in the environment.
/// Diagnostics only; the rewrite does not depend on it.
fn trace_on() -> bool {
    std::env::var_os("UNLACE_LOOPEXIT_TRACE").is_some()
}

/// A short name for the statement kind, for the trace.
fn kind_name(tree: &CTree, id: StmtId) -> &'static str {
    match tree.stmt(id).kind {
        StmtKind::Seq(_) => "seq",
        StmtKind::Ops { .. } => "ops",
        StmtKind::Stmts { .. } => "stmts",
        StmtKind::Expr(_) => "expr",
        StmtKind::If { .. } => "if",
        StmtKind::While { .. } => "while",
        StmtKind::DoWhile { .. } => "dowhile",
        StmtKind::For { .. } => "for",
        StmtKind::Loop { .. } => "loop",
        StmtKind::Switch { .. } => "switch",
        StmtKind::SwitchOf { .. } => "switchof",
        StmtKind::Goto { .. } => "goto",
        StmtKind::Return { .. } => "return",
        StmtKind::Try { .. } => "try",
        StmtKind::JavaTry => "javatry",
        StmtKind::CmovSwitch { .. } => "cmovswitch",
        StmtKind::Label { .. } => "label",
        StmtKind::Opaque => "opaque",
    }
}

/// The leaf kinds an impure arm holds (the first few, in walk order), for the trace.
fn impure_leaves(tree: &CTree, id: StmtId, out: &mut Vec<&'static str>) {
    if is_pure(tree, id) {
        return;
    }
    match tree.stmt(id).kind {
        StmtKind::Seq(_) | StmtKind::Label { .. } | StmtKind::If { .. } => {
            for child in tree.children(id) {
                impure_leaves(tree, child, out);
            }
        }
        _ => out.push(kind_name(tree, id)),
    }
}

/// The rewrite of the loop `loop_id` (whose body is `body`), when its breaks and its one goto
/// sit in the two arms of one `if` and both arms are pure control.
fn plan(tree: &CTree, root: StmtId, loop_id: StmtId, body: StmtId) -> Option<Rewrite> {
    let trace = trace_on();
    let total = breaks_in(tree, body);
    if trace {
        eprintln!(
            "loopexit: loop {loop_id:?} breaks={total} gotos={}",
            gotos_in(tree, body).len()
        );
    }
    if total == 0 {
        return None;
    }
    if trace {
        two_if_census(tree, loop_id, body);
    }
    let (loop_seq, loop_index) = locate(tree, root, loop_id)?;
    let mut branches = Vec::new();
    flow_ifs(tree, body, &mut branches);
    for branch in branches {
        let StmtKind::If {
            pre,
            cond,
            then,
            els,
        } = tree.stmt(branch).kind
        else {
            continue;
        };
        let Some(els) = els else {
            if trace {
                eprintln!("loopexit:   if {branch:?}: rejected: no else arm");
            }
            continue;
        };
        if pre.is_some() {
            if trace {
                eprintln!("loopexit:   if {branch:?}: rejected: pre-test statement");
            }
            continue;
        }
        let (bt, be) = (breaks_in(tree, then), breaks_in(tree, els));
        let (goto_arm, break_arm, goto_on_true) = if bt == total && be == 0 {
            (els, then, false)
        } else if be == total && bt == 0 {
            (then, els, true)
        } else {
            if trace {
                eprintln!(
                    "loopexit:   if {branch:?}: rejected: breaks split then={bt} else={be} of {total}"
                );
            }
            continue;
        };
        if !is_pure(tree, goto_arm) || !is_pure(tree, break_arm) {
            if trace {
                let mut leaves = Vec::new();
                impure_leaves(tree, goto_arm, &mut leaves);
                impure_leaves(tree, break_arm, &mut leaves);
                eprintln!("loopexit:   if {branch:?}: rejected: impure arm leaves {leaves:?}");
            }
            continue;
        }
        let gotos = gotos_in(tree, goto_arm);
        let &[goto] = gotos.as_slice() else {
            if trace {
                eprintln!(
                    "loopexit:   if {branch:?}: rejected: {} gotos in goto arm",
                    gotos.len()
                );
            }
            continue;
        };
        let StmtKind::Goto { target, gototype } = tree.stmt(goto).kind else {
            continue;
        };
        if gototype != block_flags::f_goto_goto {
            if trace {
                eprintln!(
                    "loopexit:   if {branch:?}: rejected: goto type {gototype:#x} is not a plain goto"
                );
            }
            continue;
        }
        if trace {
            eprintln!("loopexit:   if {branch:?}: MATCH goto={goto:?} goto_on_true={goto_on_true}");
        }
        return Some(Rewrite {
            loop_seq,
            loop_index,
            goto,
            target,
            cond,
            goto_on_true,
        });
    }
    None
}

/// Trace-only census of the two-if form: a loop whose body holds a bare `if (c) break;` and a bare
/// `if (d) goto L;` as separate statements. Reports whether the other statements of the body can
/// write anything (conservative: any op, expression, loop or switch counts as a write). Nothing
/// is rewritten; `UNLACE_LOOPEXIT_TRACE` prints one `loopexit2:` line per such loop.
fn two_if_census(tree: &CTree, loop_id: StmtId, body: StmtId) {
    let items = match &tree.stmt(body).kind {
        StmtKind::Seq(list) => list.clone(),
        _ => vec![body],
    };
    let mut break_if = None;
    let mut goto_if = None;
    for &item in &items {
        if let StmtKind::If { then, els: None, .. } = tree.stmt(item).kind {
            if breaks_in(tree, then) > 0 && gotos_in(tree, then).is_empty() {
                break_if = Some(item);
            } else if breaks_in(tree, then) == 0 && gotos_in(tree, then).len() == 1 {
                goto_if = Some(item);
            }
        }
    }
    let (Some(break_if), Some(goto_if)) = (break_if, goto_if) else {
        return;
    };
    let others_write = items
        .iter()
        .filter(|&&item| item != break_if && item != goto_if)
        .any(|&item| may_write(tree, item));
    eprintln!(
        "loopexit2: loop {loop_id:?} two_if writes_free={} break_if={break_if:?} goto_if={goto_if:?}",
        !others_write
    );
}

/// Whether a statement can write a variable: any op, expression or loop/switch/try leaf, and any
/// `pre` statement of an `if`, counts as a write.
fn may_write(tree: &CTree, id: StmtId) -> bool {
    match &tree.stmt(id).kind {
        StmtKind::Seq(list) => list.iter().any(|&child| may_write(tree, child)),
        StmtKind::If {
            pre, then, els, ..
        } => pre.is_some() || may_write(tree, *then) || els.is_some_and(|e| may_write(tree, e)),
        StmtKind::Label { body } => may_write(tree, *body),
        StmtKind::Goto { .. } | StmtKind::Return { .. } => false,
        _ => true,
    }
}

/// Apply one rewrite: the goto becomes a break, and the guard follows the loop in its sequence.
fn apply(tree: &mut CTree, rewrite: Rewrite) {
    if let StmtKind::Goto { gototype, .. } = &mut tree.stmt_mut(rewrite.goto).kind {
        *gototype = block_flags::f_break_goto;
    }
    let cond = if rewrite.goto_on_true {
        rewrite.cond
    } else {
        tree.add_expr(ExprKind::Not(rewrite.cond))
    };
    let jump = tree.add_stmt(
        StmtKind::Goto {
            target: rewrite.target,
            gototype: block_flags::f_goto_goto,
        },
        None,
    );
    let guard = tree.add_stmt(
        StmtKind::If {
            pre: None,
            cond,
            then: jump,
            els: None,
        },
        None,
    );
    if let StmtKind::Seq(list) = &mut tree.stmt_mut(rewrite.loop_seq).kind {
        list.insert(rewrite.loop_index + 1, guard);
    }
}

/// The sequence holding `target` and the index of `target` in it, found from `root`.
fn locate(tree: &CTree, root: StmtId, target: StmtId) -> Option<(StmtId, usize)> {
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let StmtKind::Seq(list) = &tree.stmt(id).kind
            && let Some(index) = list.iter().position(|&child| child == target)
        {
            return Some((id, index));
        }
        stack.extend(tree.children(id));
    }
    None
}

/// The statements a flow walk enters: a sequence's items, an if's arms and a label's body. Loops
/// and switches are not entered, so their breaks and gotos belong to them.
fn flow_children(tree: &CTree, id: StmtId) -> Vec<StmtId> {
    match &tree.stmt(id).kind {
        StmtKind::Seq(list) => list.clone(),
        StmtKind::If { then, els, .. } => std::iter::once(*then).chain(*els).collect(),
        StmtKind::Label { body } => vec![*body],
        _ => Vec::new(),
    }
}

/// The `break` gotos a flow walk from `id` reaches.
fn breaks_in(tree: &CTree, id: StmtId) -> usize {
    match tree.stmt(id).kind {
        StmtKind::Goto { gototype, .. } => usize::from(gototype == block_flags::f_break_goto),
        _ => flow_children(tree, id)
            .into_iter()
            .map(|child| breaks_in(tree, child))
            .sum(),
    }
}

/// The gotos (of any type) a flow walk from `id` reaches.
fn gotos_in(tree: &CTree, id: StmtId) -> Vec<StmtId> {
    match tree.stmt(id).kind {
        StmtKind::Goto { .. } => vec![id],
        _ => flow_children(tree, id)
            .into_iter()
            .flat_map(|child| gotos_in(tree, child))
            .collect(),
    }
}

/// Every `if` a flow walk from `id` reaches, the statement itself included.
fn flow_ifs(tree: &CTree, id: StmtId, out: &mut Vec<StmtId>) {
    if matches!(tree.stmt(id).kind, StmtKind::If { .. }) {
        out.push(id);
    }
    for child in flow_children(tree, id) {
        flow_ifs(tree, child, out);
    }
}

/// Pure control: a goto, or a sequence, label or pre-test-free if of pure control. Any statement
/// that prints an expression, a return, a loop or a switch makes the arm impure, because it could
/// write what the condition reads.
fn is_pure(tree: &CTree, id: StmtId) -> bool {
    match &tree.stmt(id).kind {
        StmtKind::Goto { .. } => true,
        StmtKind::Seq(list) => list.iter().all(|&child| is_pure(tree, child)),
        StmtKind::Label { body } => is_pure(tree, *body),
        StmtKind::If {
            pre: None,
            then,
            els,
            ..
        } => is_pure(tree, *then) && els.is_none_or(|e| is_pure(tree, e)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A loop with one `if`: `exit` (a break) in the then arm and `jump` (a goto to `block`)
    /// in the else arm, followed by a return.
    fn loop_with_exit_and_goto(
        tree: &mut CTree,
        cond: ExprId,
        exit: StmtId,
        jump: StmtId,
    ) -> (StmtId, StmtId, StmtId) {
        let branch = tree.add_stmt(
            StmtKind::If {
                pre: None,
                cond,
                then: exit,
                els: Some(jump),
            },
            None,
        );
        let body = tree.add_stmt(StmtKind::Seq(vec![branch]), None);
        let lp = tree.add_stmt(StmtKind::Loop { body }, None);
        let rest = tree.add_stmt(
            StmtKind::Return {
                value: None,
                op: None,
            },
            None,
        );
        let root = tree.add_stmt(StmtKind::Seq(vec![lp, rest]), None);
        tree.set_root(root);
        (root, lp, rest)
    }

    #[test]
    fn goto_in_else_arm_becomes_break_and_negated_guard_follows_loop() {
        let block = BlockId::default();
        let mut tree = CTree::new();
        let c = tree.add_expr(ExprKind::Const { value: 1, size: 1 });
        let exit = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_break_goto,
            },
            None,
        );
        let jump = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_goto_goto,
            },
            None,
        );
        let (root, lp, rest) = loop_with_exit_and_goto(&mut tree, c, exit, jump);

        assert_eq!(merge_loop_exits(&mut tree), 1);
        assert_eq!(
            tree.stmt(jump).kind,
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_break_goto,
            }
        );
        let children = tree.children(root);
        assert_eq!(children.len(), 3);
        assert_eq!(children[0], lp);
        assert_eq!(children[2], rest);
        let StmtKind::If {
            cond,
            then,
            els: None,
            ..
        } = tree.stmt(children[1]).kind
        else {
            panic!("the guard follows the loop");
        };
        assert_eq!(tree.expr(cond).kind, ExprKind::Not(c));
        assert_eq!(
            tree.stmt(then).kind,
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_goto_goto,
            }
        );
    }

    #[test]
    fn goto_in_then_arm_keeps_the_condition() {
        let block = BlockId::default();
        let mut tree = CTree::new();
        let c = tree.add_expr(ExprKind::Const { value: 1, size: 1 });
        let exit = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_break_goto,
            },
            None,
        );
        let jump = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_goto_goto,
            },
            None,
        );
        // Swap the arms: the goto is now the then arm.
        let branch = tree.add_stmt(
            StmtKind::If {
                pre: None,
                cond: c,
                then: jump,
                els: Some(exit),
            },
            None,
        );
        let body = tree.add_stmt(StmtKind::Seq(vec![branch]), None);
        let lp = tree.add_stmt(StmtKind::Loop { body }, None);
        let root = tree.add_stmt(StmtKind::Seq(vec![lp]), None);
        tree.set_root(root);

        assert_eq!(merge_loop_exits(&mut tree), 1);
        let children = tree.children(root);
        let StmtKind::If { cond, .. } = tree.stmt(children[1]).kind else {
            panic!("the guard follows the loop");
        };
        assert_eq!(cond, c);
    }

    #[test]
    fn arm_with_a_statement_is_not_merged() {
        let block = BlockId::default();
        let mut tree = CTree::new();
        let c = tree.add_expr(ExprKind::Const { value: 1, size: 1 });
        let exit = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_break_goto,
            },
            None,
        );
        let jump = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_goto_goto,
            },
            None,
        );
        let effect = tree.add_stmt(StmtKind::Expr(c), None);
        let els = tree.add_stmt(StmtKind::Seq(vec![effect, jump]), None);
        let branch = tree.add_stmt(
            StmtKind::If {
                pre: None,
                cond: c,
                then: exit,
                els: Some(els),
            },
            None,
        );
        let body = tree.add_stmt(StmtKind::Seq(vec![branch]), None);
        let lp = tree.add_stmt(StmtKind::Loop { body }, None);
        let root = tree.add_stmt(StmtKind::Seq(vec![lp]), None);
        tree.set_root(root);

        assert_eq!(merge_loop_exits(&mut tree), 0);
        assert_eq!(
            tree.stmt(jump).kind,
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_goto_goto,
            }
        );
        assert_eq!(tree.children(root).len(), 1);
    }

    #[test]
    fn breaks_on_both_arms_are_not_merged() {
        let block = BlockId::default();
        let mut tree = CTree::new();
        let c = tree.add_expr(ExprKind::Const { value: 1, size: 1 });
        let exit = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_break_goto,
            },
            None,
        );
        let exit2 = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_break_goto,
            },
            None,
        );
        let jump = tree.add_stmt(
            StmtKind::Goto {
                target: block,
                gototype: block_flags::f_goto_goto,
            },
            None,
        );
        let els = tree.add_stmt(StmtKind::Seq(vec![exit2, jump]), None);
        let branch = tree.add_stmt(
            StmtKind::If {
                pre: None,
                cond: c,
                then: exit,
                els: Some(els),
            },
            None,
        );
        let body = tree.add_stmt(StmtKind::Seq(vec![branch]), None);
        let lp = tree.add_stmt(StmtKind::Loop { body }, None);
        let root = tree.add_stmt(StmtKind::Seq(vec![lp]), None);
        tree.set_root(root);

        assert_eq!(merge_loop_exits(&mut tree), 0);
    }
}
