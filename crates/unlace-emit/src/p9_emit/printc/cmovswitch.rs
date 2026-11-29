//! (unlace `cmovswitch`) A run of cmov tests on one discriminant printed as one `switch`.
//!
//! `crate::cmovswitch` finds the runs (`if (x == K) dst = valK;` tests of one list, at least three).
//! This module reads each test from the tree, rewrites the run's first statement into a
//! `StmtKind::CmovSwitch` and the rest into empty sequences, and prints the switch. Only C output
//! takes it, and only with `option cmovswitch on`.

use super::modifiers;
use super::*;
use crate::block::BlockType;
use crate::ctree::{CTree, ExprKind, StmtId, StmtKind};

/// One cmov test read from the tree.
struct CmovLeaf {
    /// The discriminant, case value and destination the run rules compare.
    test: crate::cmovswitch::CmovTest<VarnodeId, VarnodeId>,
    /// The `IntEqual` op that makes the tested condition.
    op: OpId,
    /// The statement the test runs when the value matches.
    body: StmtId,
}

/// A run to rewrite: `head` becomes the switch, `rest` become empty sequences.
struct CmovPlan {
    head: StmtId,
    rest: Vec<StmtId>,
    disc: VarnodeId,
    op: OpId,
    arms: Vec<(u64, StmtId)>,
}

impl PrintC {
    /// Row `cmovswitch` (`option cmovswitch on`, C output): in each block list, every run of cmov
    /// tests that `find_cmov_run` accepts becomes one switch statement.
    pub(super) fn ctree_cmov_switches(&mut self, fd: &Funcdata, arch: &Architecture) {
        if !arch.unlace_options.get::<crate::ctree::Cmovswitch>().0
            || self.out_lang != crate::lang::OutLang::C
        {
            return;
        }
        let plans = {
            let Some(tree) = self.ctree.as_ref() else {
                return;
            };
            let mut plans = Vec::new();
            for id in tree.stmt_ids() {
                let stmt = tree.stmt(id);
                let StmtKind::Seq(children) = &stmt.kind else {
                    continue;
                };
                let Some(blk) = stmt.origin else {
                    continue;
                };
                if tree.node_for(blk) != Some(id)
                    || fd.sblocks_ref().block(blk).get_type() != BlockType::Ls
                {
                    continue;
                }
                let leaves: Vec<Option<CmovLeaf>> = children
                    .iter()
                    .map(|child| self.cmov_leaf(fd, tree, *child))
                    .collect();
                let tests: Vec<Option<crate::cmovswitch::CmovTest<VarnodeId, VarnodeId>>> = leaves
                    .iter()
                    .map(|leaf| leaf.as_ref().map(|leaf| leaf.test.clone()))
                    .collect();
                let mut base = 0;
                while let Some(run) = crate::cmovswitch::find_cmov_run(&tests[base..]) {
                    let start = base + run.start;
                    let end = start + run.len;
                    let arms: Vec<(u64, StmtId)> = (start..end)
                        .filter_map(|k| leaves[k].as_ref().map(|leaf| (leaf.test.value, leaf.body)))
                        .collect();
                    let Some(first) = leaves[start].as_ref() else {
                        break;
                    };
                    plans.push(CmovPlan {
                        head: children[start],
                        rest: children[start + 1..end].to_vec(),
                        disc: first.test.discriminant,
                        op: first.op,
                        arms,
                    });
                    base = end;
                }
            }
            plans
        };
        let Some(tree) = self.ctree.as_mut() else {
            return;
        };
        for plan in plans {
            tree.stmt_mut(plan.head).kind = StmtKind::CmovSwitch {
                disc: plan.disc,
                op: plan.op,
                arms: plan.arms,
            };
            for sid in plan.rest {
                tree.stmt_mut(sid).kind = StmtKind::Seq(Vec::new());
            }
        }
    }

    /// The cmov test `id` is, when it is one: an `if` without else whose condition is a bare
    /// basic block ending in a `CBRANCH` on `x == K` (one side a constant), with the polarity
    /// the printer did not flip, and whose body is a single `COPY` of a constant to one
    /// destination.
    fn cmov_leaf(&self, fd: &Funcdata, tree: &CTree, id: StmtId) -> Option<CmovLeaf> {
        let stmt = tree.stmt(id);
        let StmtKind::If {
            cond,
            then,
            els: None,
            ..
        } = &stmt.kind
        else {
            return None;
        };
        let ExprKind::Branch(cb) = tree.expr(*cond).kind else {
            return None;
        };
        if fd.sblocks_ref().block(cb).get_type() != BlockType::Basic {
            return None;
        }
        let mut branch = None;
        let mut cur = fd.bb_op_head(cb);
        while let Some(op) = cur {
            cur = fd.bb_op_next(op);
            if fd
                .obank()
                .get(op)
                .is_some_and(|o| o.code() == OpCode::CPUI_CBRANCH)
            {
                branch = Some(op);
            }
        }
        let branch = branch?;
        let br = fd.obank().get(branch)?;
        if br.is_boolean_flip() || self.flipped_branches.contains(&branch) {
            return None;
        }
        let eq = fd.vbank().get(br.get_in(1)?)?.get_def()?;
        let cmp = fd.obank().get(eq)?;
        if cmp.code() != OpCode::CPUI_INT_EQUAL {
            return None;
        }
        let (a, b) = (cmp.get_in(0)?, cmp.get_in(1)?);
        let (disc, konst) = if fd.vbank().get(b)?.is_constant() {
            (a, b)
        } else if fd.vbank().get(a)?.is_constant() {
            (b, a)
        } else {
            return None;
        };
        let value = fd.vbank().get(konst)?.get_offset();
        let body = *then;
        let dest = self.arm_dest(fd, tree.stmt(body).origin?)?;
        Some(CmovLeaf {
            test: crate::cmovswitch::CmovTest {
                discriminant: disc,
                value,
                dest,
            },
            op: eq,
            body,
        })
    }

    /// The destination of the one `COPY` of a constant that the block `blk` holds, when it holds
    /// no other op.
    fn arm_dest(&self, fd: &Funcdata, blk: BlockId) -> Option<VarnodeId> {
        let under = match fd.sblocks_ref().block(blk).get_type() {
            BlockType::Copy => fd.sblocks_ref().block(blk).get_copy()?,
            BlockType::Basic => blk,
            _ => return None,
        };
        let mut only = None;
        let mut count = 0usize;
        let mut cur = fd.bb_op_head(under);
        while let Some(op) = cur {
            cur = fd.bb_op_next(op);
            let Some(o) = fd.obank().get(op) else {
                continue;
            };
            if o.is_branch() {
                continue;
            }
            count += 1;
            only = Some(o);
        }
        if count != 1 {
            return None;
        }
        let o = only?;
        if o.code() != OpCode::CPUI_COPY {
            return None;
        }
        if !fd.vbank().get(o.get_in(0)?)?.is_constant() {
            return None;
        }
        o.get_out()
    }

    /// Print the switch `disc` of the statement in `head` with its arms: `switch (x) {` then
    /// `case K:` with the arm's body and a `break;` for each arm, then `}`.
    pub(super) fn emit_cmov_switch(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        head: BlockId,
        disc: VarnodeId,
        op: OpId,
        arms: &[(u64, StmtId)],
    ) {
        let size = fd.vbank().get(disc).map_or(4, |v| v.get_size());
        self.context.push_mod();
        self.context
            .unset_mod(modifiers::NO_BRANCH | modifiers::ONLY_BRANCH);
        self.emit.tag_line();
        self.emit
            .print(self.lang().kw_switch, SyntaxHighlight::KeywordColor);
        self.emit.spaces(1, 0);
        self.emit.print("(", SyntaxHighlight::NoColor);
        self.push_vn_ir(fd, arch, disc, op);
        self.recurse();
        self.emit.print(")", SyntaxHighlight::NoColor);
        let brace_id = self.emit.open_brace_indent(
            self.lang().kw_open_curly,
            self.output_brace(self.options.brace_switch),
        );
        for &(value, body) in arms {
            self.emit_numeric_case_label(value, size, false, None);
            let indent = self.emit.start_indent();
            let block = self.emit.begin_block(0);
            self.emit_ctree_arm(fd, arch, body);
            self.emit.tag_line();
            self.emit_goto_statement(fd, head, head, crate::block::block_flags::f_break_goto);
            self.emit.end_block(block);
            self.emit.stop_indent(indent);
        }
        self.emit.tag_line();
        self.emit
            .close_brace_indent(self.lang().kw_close_curly, brace_id);
        self.context.pop_mod();
    }
}
