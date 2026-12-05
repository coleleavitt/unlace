//! (unlace `cmovswitch`) A run of cmov tests on one discriminant printed as one `switch`.
//!
//! `crate::cmovswitch` finds the runs (`if (x == K) dst = valK;` tests of one list, at least three).
//! This module reads each test from the tree, rewrites the run's first statement into a
//! `StmtKind::CmovSwitch` and the rest into empty sequences, and prints the switch. Only C output
//! takes it, and only with `option cmovswitch on`.
//!
//! A clang cmov chain (`d1 = c; if (x == K) d1 = a; d2 = b; if (x != L) d2 = d1; ...`, one
//! destination per link) is the second form: `crate::cmovswitch::fold_raw_chain` folds it, the first
//! test becomes a `StmtKind::CmovChain` and the other tests empty sequences, and the switch sets the
//! last destination in each case. The earlier destinations must have no reader outside the chain.

use super::modifiers;
use super::*;
use crate::block::BlockType;
use crate::cmovswitch::{LinkThen, RawLink};
use crate::context::HighVariableId;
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

/// One link of a clang cmov chain read from the tree: `d = setup; if (x == key) d = then;`.
struct ChainLeaf {
    /// The `if`, its condition block and the block of its body: the blocks that must print no label.
    blocks: [BlockId; 3],
    /// The tree statement of the `if`.
    stmt: StmtId,
    /// The condition block, and the ops of it other than the setup copy.
    cond: BlockId,
    rest: Vec<OpId>,
    /// The tested varnode and the comparison that tests it.
    disc: VarnodeId,
    cmp: OpId,
    /// The link, its values as the `COPY` ops that carry them.
    link: RawLink<OpId>,
    setup: OpId,
    then: OpId,
    /// The destination's high variable, and for a `then` that copies a variable, that variable's.
    dest: HighVariableId,
    then_src: Option<HighVariableId>,
}

/// A chain to rewrite: `head` becomes the switch, `rest` become empty sequences.
struct ChainPlan {
    head: StmtId,
    rest: Vec<StmtId>,
    cond: BlockId,
    pre: Vec<OpId>,
    disc: VarnodeId,
    op: OpId,
    dest: VarnodeId,
    arms: Vec<(u64, OpId)>,
    default: OpId,
}

/// What `emit_cmov_chain` prints: the `CmovChain` node's parts.
pub(super) struct ChainPrint<'a> {
    pub head: BlockId,
    pub cond: BlockId,
    pub pre: &'a [OpId],
    pub disc: VarnodeId,
    pub op: OpId,
    pub dest: VarnodeId,
    pub arms: &'a [(u64, OpId)],
    pub default: OpId,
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
        let (plans, chains) = {
            let Some(tree) = self.ctree.as_ref() else {
                return;
            };
            let mut plans = Vec::new();
            let mut chains = Vec::new();
            for id in tree.stmt_ids() {
                let stmt = tree.stmt(id);
                let StmtKind::Seq(children) = &stmt.kind else {
                    continue;
                };
                let Some(blk) = stmt.origin else {
                    continue;
                };
                if std::env::var_os("UNLACE_CMOV_TRACE").is_some() {
                    eprintln!("{}", tree.dump());
                    eprintln!(
                        "cmovchain: {} seq {id:?} type {:?} node {}",
                        fd.get_name(),
                        fd.sblocks_ref().block(blk).get_type(),
                        tree.node_for(blk) == Some(id)
                    );
                }
                if tree.node_for(blk) != Some(id)
                    || fd.sblocks_ref().block(blk).get_type() != BlockType::Ls
                {
                    continue;
                }
                if std::env::var_os("UNLACE_CMOV_TRACE").is_some() {
                    eprintln!(
                        "cmovchain: {} list {id:?} of {} items",
                        fd.get_name(),
                        children.len()
                    );
                }
                let mut taken = vec![false; children.len()];
                for (start, len, plan) in self.cmov_chains(fd, tree, children) {
                    taken[start..start + len].fill(true);
                    chains.push(plan);
                }
                let leaves: Vec<Option<CmovLeaf>> = children
                    .iter()
                    .enumerate()
                    .map(|(k, child)| {
                        if taken[k] {
                            None
                        } else {
                            self.cmov_leaf(fd, tree, *child)
                        }
                    })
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
            (plans, chains)
        };
        let Some(tree) = self.ctree.as_mut() else {
            return;
        };
        for plan in chains {
            tree.stmt_mut(plan.head).kind = StmtKind::CmovChain {
                cond: plan.cond,
                pre: plan.pre,
                disc: plan.disc,
                op: plan.op,
                dest: plan.dest,
                arms: plan.arms,
                default: plan.default,
            };
            for sid in plan.rest {
                tree.stmt_mut(sid).kind = StmtKind::Seq(Vec::new());
            }
        }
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

    /// The cmov test `id` is, when it is one: an `if` without else whose condition is a basic
    /// block (or its copy) that prints nothing but its `CBRANCH`, a `CBRANCH` on `x == K` (one side a constant), with the polarity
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
        let under = self.cond_ops_block(fd, cb)?;
        if self.cond_prints_statements(fd, under) {
            return None;
        }
        let mut branch = None;
        let mut cur = fd.bb_op_head(under);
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

    /// The basic block (in the flow graph) whose ops the condition block `cb` holds.
    fn cond_ops_block(&self, fd: &Funcdata, cb: BlockId) -> Option<BlockId> {
        match fd.sblocks_ref().block(cb).get_type() {
            BlockType::Copy => fd.sblocks_ref().block(cb).get_copy(),
            BlockType::Basic => Some(cb),
            _ => None,
        }
    }

    /// The ops of the basic block `under`, in order.
    fn block_ops(fd: &Funcdata, under: BlockId) -> Vec<OpId> {
        let mut ops = Vec::new();
        let mut cur = fd.bb_op_head(under);
        while let Some(op) = cur {
            ops.push(op);
            cur = fd.bb_op_next(op);
        }
        ops
    }

    /// Whether `op` prints as a statement of its block: not a branch, not suppressed and not
    /// folded into the expression that reads its output.
    fn prints_statement(&self, fd: &Funcdata, op: OpId) -> bool {
        let Some(o) = fd.obank().get(op) else {
            return false;
        };
        if o.is_branch() || self.is_suppressed_statement(fd, op) {
            return false;
        }
        !o.get_out()
            .and_then(|out| fd.vbank().get(out))
            .is_some_and(|v| v.is_implied())
    }

    /// Whether the condition block `under` prints any statement above its test.
    fn cond_prints_statements(&self, fd: &Funcdata, under: BlockId) -> bool {
        Self::block_ops(fd, under)
            .into_iter()
            .any(|op| self.prints_statement(fd, op))
    }

    /// The one `COPY` the block `blk` holds besides its branch.
    fn sole_copy(&self, fd: &Funcdata, blk: BlockId) -> Option<OpId> {
        let under = match fd.sblocks_ref().block(blk).get_type() {
            BlockType::Copy => fd.sblocks_ref().block(blk).get_copy()?,
            BlockType::Basic => blk,
            _ => return None,
        };
        let ops: Vec<OpId> = Self::block_ops(fd, under)
            .into_iter()
            .filter(|op| fd.obank().get(*op).is_some_and(|o| !o.is_branch()))
            .collect();
        let [op] = ops[..] else {
            return None;
        };
        let o = fd.obank().get(op)?;
        (o.code() == OpCode::CPUI_COPY && o.get_out().is_some()).then_some(op)
    }

    /// The test a condition block makes, as the printer prints it: the tested varnode, the
    /// comparison, the constant, and whether the printed test is `==` (otherwise `!=`).
    fn eq_test(&self, fd: &Funcdata, branch: OpId) -> Option<(VarnodeId, OpId, u64, bool)> {
        let br = fd.obank().get(branch)?;
        if br.code() != OpCode::CPUI_CBRANCH {
            return None;
        }
        let flip = br.is_boolean_flip() != self.flipped_branches.contains(&branch);
        let cmp_op = fd.vbank().get(br.get_in(1)?)?.get_def()?;
        let cmp = fd.obank().get(cmp_op)?;
        let equal = match cmp.code() {
            OpCode::CPUI_INT_EQUAL => true,
            OpCode::CPUI_INT_NOTEQUAL => false,
            _ => return None,
        };
        let (a, b) = (cmp.get_in(0)?, cmp.get_in(1)?);
        let (disc, konst) = if fd.vbank().get(b)?.is_constant() {
            (a, b)
        } else if fd.vbank().get(a)?.is_constant() {
            (b, a)
        } else {
            return None;
        };
        let key = fd.vbank().get(konst)?.get_offset();
        Some((disc, cmp_op, key, equal != flip))
    }

    /// The link of a clang cmov chain the `if` `id` is, when it is one: `d = c;` as the last
    /// statement its condition block prints, then `if (x == K)` or `if (x != K)` over a body that
    /// is one `COPY` into the same variable. The error says why `id` is not one.
    fn chain_leaf(
        &self,
        fd: &Funcdata,
        tree: &CTree,
        id: StmtId,
    ) -> Result<ChainLeaf, &'static str> {
        let stmt = tree.stmt(id);
        let StmtKind::If {
            cond,
            then,
            els: None,
            ..
        } = &stmt.kind
        else {
            return Err("not an if without else");
        };
        let ExprKind::Branch(cb) = tree.expr(*cond).kind else {
            return Err("condition is not a branch block");
        };
        let under = self.cond_ops_block(fd, cb).ok_or("condition block kind")?;
        let all = Self::block_ops(fd, under);
        let (disc, cmp, key, eq) = all
            .last()
            .and_then(|branch| self.eq_test(fd, *branch))
            .ok_or("test is not x ==/!= constant")?;
        let setup = *all
            .iter()
            .rfind(|op| self.prints_statement(fd, **op))
            .ok_or("condition block prints no statement")?;
        let setup_op = fd.obank().get(setup).ok_or("stale op")?;
        if setup_op.code() != OpCode::CPUI_COPY
            || !setup_op
                .get_in(0)
                .and_then(|vn| fd.vbank().get(vn))
                .is_some_and(|v| v.is_constant())
        {
            if std::env::var_os("UNLACE_CMOV_TRACE").is_some() {
                for op in &all {
                    if let Some(o) = fd.obank().get(*op) {
                        eprintln!(
                            "cmovchain:   op {op:?} {:?} prints={}",
                            o.code(),
                            self.prints_statement(fd, *op)
                        );
                    }
                }
            }
            return Err("last statement is not a constant copy");
        }
        let dest = setup_op
            .get_out()
            .and_then(|vn| fd.vbank().get(vn))
            .and_then(|v| v.get_high())
            .ok_or("setup copy has no high variable")?;
        let then_blk = tree.stmt(*then).origin.ok_or("body has no block")?;
        let then_op = self.sole_copy(fd, then_blk).ok_or("body is not one copy")?;
        let t = fd.obank().get(then_op).ok_or("stale op")?;
        let then_high = t
            .get_out()
            .and_then(|vn| fd.vbank().get(vn))
            .and_then(|v| v.get_high());
        if then_high != Some(dest) {
            return Err("body writes another variable");
        }
        let source = t
            .get_in(0)
            .and_then(|vn| fd.vbank().get(vn))
            .ok_or("body copy has no source")?;
        let (then, then_src) = if source.is_constant() {
            (LinkThen::Const(then_op), None)
        } else {
            (
                LinkThen::Prev,
                Some(source.get_high().ok_or("source has no high variable")?),
            )
        };
        Ok(ChainLeaf {
            blocks: [stmt.origin.ok_or("if has no block")?, cb, then_blk],
            stmt: id,
            cond: cb,
            rest: all.into_iter().filter(|op| *op != setup).collect(),
            disc,
            cmp,
            link: RawLink {
                key,
                eq,
                setup,
                then,
            },
            setup,
            then: then_op,
            dest,
            then_src,
        })
    }

    /// Whether the variable the link `prev` sets is read only by the `COPY` `reader` and by the
    /// merges of its own variable, and written only by the chain: then no value of it outlives
    /// the chain.
    fn chain_dest_private(&self, fd: &Funcdata, prev: &ChainLeaf, reader: OpId) -> bool {
        let Some(high) = fd.high_bank().get(prev.dest) else {
            return false;
        };
        let merges_into_dest = |op: OpId| {
            fd.obank().get(op).is_some_and(|o| {
                o.code() == OpCode::CPUI_MULTIEQUAL
                    && o.get_out()
                        .and_then(|out| fd.vbank().get(out))
                        .and_then(|v| v.get_high())
                        == Some(prev.dest)
            })
        };
        (0..high.num_instances()).all(|k| {
            let Some(v) = fd.vbank().get(high.get_instance(k)) else {
                return false;
            };
            v.get_def()
                .is_some_and(|def| def == prev.setup || def == prev.then || merges_into_dest(def))
                && v.descend_iter()
                    .all(|user| user == reader || merges_into_dest(user))
        })
    }

    /// The clang cmov chains of one block list: runs of at least `MIN_CMOV_CASES` links (see
    /// `fold_raw_chain`) whose earlier destinations nothing else reads and that need no label.
    /// Each result is the run's first index, its length and the rewrite.
    fn cmov_chains(
        &self,
        fd: &Funcdata,
        tree: &CTree,
        children: &[StmtId],
    ) -> Vec<(usize, usize, ChainPlan)> {
        let trace = std::env::var_os("UNLACE_CMOV_TRACE").is_some();
        let leaves: Vec<Option<ChainLeaf>> = children
            .iter()
            .map(|child| match self.chain_leaf(fd, tree, *child) {
                Ok(leaf) => Some(leaf),
                Err(why) => {
                    if trace {
                        eprintln!("cmovchain: {} {child:?}: not a link: {why}", fd.get_name());
                    }
                    None
                }
            })
            .collect();
        let mut found = Vec::new();
        let mut i = 0;
        while i < leaves.len() {
            let Some(first) = &leaves[i] else {
                i += 1;
                continue;
            };
            if !matches!(first.link.then, LinkThen::Const(_)) {
                i += 1;
                continue;
            }
            let mut j = i + 1;
            while let (Some(prev), Some(next)) =
                (&leaves[j - 1], leaves.get(j).and_then(|l| l.as_ref()))
            {
                if next.disc != first.disc
                    || next.link.then != LinkThen::Prev
                    || next.link.eq
                    || !next.rest.iter().all(|op| !self.prints_statement(fd, *op))
                    || next.then_src != Some(prev.dest)
                    || next.dest == prev.dest
                {
                    break;
                }
                j += 1;
            }
            let run: Vec<&ChainLeaf> = leaves[i..j].iter().flatten().collect();
            let plan = self.chain_plan(fd, &run);
            if trace {
                eprintln!(
                    "cmovchain: {} links {i}..{j}: plan {}",
                    fd.get_name(),
                    plan.is_some()
                );
            }
            match plan {
                Some(plan) => {
                    found.push((i, run.len(), plan));
                    i = j;
                }
                None => i += 1,
            }
        }
        found
    }

    /// The rewrite of one run of chain links, when it folds and nothing outside the chain would
    /// notice.
    fn chain_plan(&self, fd: &Funcdata, run: &[&ChainLeaf]) -> Option<ChainPlan> {
        let links: Vec<RawLink<OpId>> = run.iter().map(|leaf| leaf.link.clone()).collect();
        let fold = crate::cmovswitch::fold_raw_chain(&links)?;
        if run
            .iter()
            .any(|leaf| leaf.blocks.iter().any(|b| self.label_line_wanted(fd, *b)))
        {
            return None;
        }
        if run
            .windows(2)
            .any(|pair| !self.chain_dest_private(fd, pair[0], pair[1].then))
        {
            return None;
        }
        let first = run.first()?;
        let last = run.last()?;
        Some(ChainPlan {
            head: first.stmt,
            rest: run[1..].iter().map(|leaf| leaf.stmt).collect(),
            cond: first.cond,
            pre: first.rest.clone(),
            disc: first.disc,
            op: first.cmp,
            dest: fd.obank().get(last.setup)?.get_out()?,
            arms: fold.arms,
            default: fold.default,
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

    /// Print a `CmovChain`: the ops of the first test's condition block that still print, then
    /// `switch (x) {`, one `case K:` per arm and a `default:`, each setting `dest` to its value and
    /// ending in `break;`.
    pub(super) fn emit_cmov_chain(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        chain: &ChainPrint<'_>,
    ) {
        let size = fd.vbank().get(chain.disc).map_or(4, |v| v.get_size());
        self.context.push_mod();
        self.context
            .unset_mod(modifiers::NO_BRANCH | modifiers::ONLY_BRANCH);
        if !chain.pre.is_empty() {
            self.context.push_mod();
            self.context.set_mod(modifiers::NO_BRANCH);
            match fd.sblocks_ref().block(chain.cond).get_type() {
                BlockType::Copy => self.emit_block_copy_body(fd, arch, chain.cond, Some(chain.pre)),
                _ => self.emit_basic_block_ops_in(fd, arch, chain.cond, false, Some(chain.pre)),
            }
            self.context.pop_mod();
        }
        self.emit.tag_line();
        self.emit
            .print(self.lang().kw_switch, SyntaxHighlight::KeywordColor);
        self.emit.spaces(1, 0);
        self.emit.print("(", SyntaxHighlight::NoColor);
        self.push_vn_ir(fd, arch, chain.disc, chain.op);
        self.recurse();
        self.emit.print(")", SyntaxHighlight::NoColor);
        let brace_id = self.emit.open_brace_indent(
            self.lang().kw_open_curly,
            self.output_brace(self.options.brace_switch),
        );
        for &(value, copy) in chain.arms {
            self.emit_numeric_case_label(value, size, false, None);
            self.emit_chain_case_body(fd, arch, chain, copy);
        }
        self.emit_default_case_label(0, &MarkupRef::none());
        self.emit_chain_case_body(fd, arch, chain, chain.default);
        self.emit.tag_line();
        self.emit
            .close_brace_indent(self.lang().kw_close_curly, brace_id);
        self.context.pop_mod();
    }

    /// The body of one case of a chain switch: `dest = <value of copy>;` and `break;`.
    fn emit_chain_case_body(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        chain: &ChainPrint<'_>,
        copy: OpId,
    ) {
        let indent = self.emit.start_indent();
        let block = self.emit.begin_block(0);
        self.emit.tag_line();
        let markup = self.op_markup(fd, copy);
        let statement = self.emit.begin_statement(&markup);
        self.push_vn_explicit_ir(fd, arch, chain.dest, copy);
        self.emit.spaces(1, 0);
        self.emit.tag_op(
            self.op_spelling(&tokens::ASSIGNMENT),
            SyntaxHighlight::NoColor,
            &MarkupRef::none(),
        );
        self.emit.spaces(1, 0);
        self.op_push_ir(fd, arch, copy, None);
        self.recurse();
        self.emit.end_statement(statement);
        self.emit
            .print(self.lang().kw_semicolon, SyntaxHighlight::NoColor);
        self.emit.tag_line();
        self.emit_goto_statement(
            fd,
            chain.head,
            chain.head,
            crate::block::block_flags::f_break_goto,
        );
        self.emit.end_block(block);
        self.emit.stop_indent(indent);
    }
}
