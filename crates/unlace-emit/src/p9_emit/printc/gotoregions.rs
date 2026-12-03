//! (unlace `rustgotoblocks`) Printing the labeled blocks and loops of the goto plan
//! ([`crate::rustgotoblocks`]) between the statements of a list.

use super::*;
use crate::ctree::{StmtId, StmtKind};
use crate::rustgotoblocks::{Flat, JumpScope, Region, RegionKind};
use std::collections::BTreeMap;

/// (unlace `rustgotoblocks`) The flat a top list is printing ([`PrintC::begin_goto_flat`]).
#[derive(Clone, Debug, Default)]
pub(super) struct FlatPrint {
    /// The inline lists printed in place, with the tree statements they print from.
    inline: BTreeMap<BlockId, Option<Vec<StmtId>>>,
    /// The statement each printed item `(list, k)` starts.
    hooks: BTreeMap<(BlockId, usize), usize>,
    /// The regions that print.
    regions: Vec<Region>,
    /// The flat's statement count.
    len: usize,
}

impl PrintC {
    /// Before the top list `blk` prints its components `list` (from the tree statements `items`
    /// when given): start printing its flat when the plan gives it regions. The `Ls` items the
    /// flat takes apart print in place when they print their own items one for one; any other
    /// prints whole, and the regions that open or close inside it are dropped, so their gotos
    /// keep the marker. Returns whether the flat started; [`Self::end_goto_flat`] ends it.
    pub(super) fn begin_goto_flat(
        &mut self,
        fd: &Funcdata,
        blk: BlockId,
        list: &[BlockId],
        items: Option<&[StmtId]>,
    ) -> bool {
        let Some(flat) = self.goto_plan.flat(blk).cloned() else {
            return false;
        };
        if list != fd.sblocks_ref().block(blk).get_list()
            || items.is_some_and(|items| !self.stand_for(items, list))
        {
            return false;
        }
        let mut print = FlatPrint {
            inline: BTreeMap::new(),
            hooks: BTreeMap::new(),
            regions: Vec::new(),
            len: flat.statements.len(),
        };
        let mut whole = Vec::new();
        self.place_flat_items(fd, &flat, blk, list, items, &mut print, &mut whole);
        let inside = |at: usize| whole.iter().any(|&(a, b)| a < at && at < b);
        print.regions = flat
            .regions
            .into_iter()
            .filter(|r| !inside(r.start) && !inside(r.end))
            .collect();
        self.goto_flats.push(print);
        true
    }

    /// Close the regions still open at the end of the flat [`Self::begin_goto_flat`] started.
    pub(super) fn end_goto_flat(&mut self, fd: &Funcdata) {
        let len = self.goto_flats.last().map_or(0, |flat| flat.len);
        self.emit_goto_boundary(fd, len);
        self.goto_flats.pop();
    }

    /// Whether the tree statements `items` stand for the blocks `list` one for one.
    fn stand_for(&self, items: &[StmtId], list: &[BlockId]) -> bool {
        let Some(tree) = self.ctree.as_ref() else {
            return false;
        };
        items.len() == list.len()
            && items
                .iter()
                .zip(list)
                .all(|(&id, &b)| tree.stmt(id).origin == Some(b))
    }

    /// Record where each item of `owner` prints in the flat: the statement whose regions open
    /// before it, or, for an inline list printed in place, its own items.
    #[allow(clippy::too_many_arguments)]
    fn place_flat_items(
        &self,
        fd: &Funcdata,
        flat: &Flat,
        owner: BlockId,
        list: &[BlockId],
        items: Option<&[StmtId]>,
        print: &mut FlatPrint,
        whole: &mut Vec<(usize, usize)>,
    ) {
        let sb = fd.sblocks_ref();
        for (k, &item) in list.iter().enumerate() {
            if let Some(&(start, end)) = flat.inline.get(&item) {
                let stmt = items.map(|items| items[k]);
                if let Some(inner) = self.inline_list_items(fd, item, stmt) {
                    let inner_list = sb.block(item).get_list().to_vec();
                    self.place_flat_items(
                        fd,
                        flat,
                        item,
                        &inner_list,
                        inner.as_deref(),
                        print,
                        whole,
                    );
                    print.inline.insert(item, inner);
                } else {
                    whole.push((start, end));
                    print.hooks.insert((owner, k), start);
                }
                continue;
            }
            if let Some(at) = flat.start_of(owner, k, sb) {
                print.hooks.insert((owner, k), at);
            }
        }
    }

    /// The tree statements the inline list `nested` prints its items from, when its printer
    /// prints them one for one in order: `Some(None)` from the blocks. `stmt` is the statement
    /// its list prints in its place, when the list prints from the tree. `None` when it prints
    /// otherwise (a `try`, a statement the tree rewrote).
    fn inline_list_items(
        &self,
        fd: &Funcdata,
        nested: BlockId,
        stmt: Option<StmtId>,
    ) -> Option<Option<Vec<StmtId>>> {
        let list = fd.sblocks_ref().block(nested).get_list().to_vec();
        if self.list_try_form(fd, nested, &list).is_some() || self.list_java_try(fd, nested, &list)
        {
            return None;
        }
        let Some(tree) = self.ctree.as_ref() else {
            return Some(None);
        };
        let id = stmt.or_else(|| tree.node_for(nested))?;
        let s = tree.stmt(id);
        match &s.kind {
            StmtKind::Seq(children)
                if s.origin == Some(nested)
                    && !children.is_empty()
                    && self.stand_for(children, &list) =>
            {
                Some(Some(children.clone()))
            }
            _ => None,
        }
    }

    /// Item `k` of the list `owner`, whose components are `list`, from the tree statement
    /// `items[k]` when given. Inside a flat ([`Self::begin_goto_flat`]), an inline list printed
    /// in place prints its items here, and any other item prints after the regions that close
    /// and open at its statement.
    pub(super) fn emit_list_entry(
        &mut self,
        fd: &Funcdata,
        arch: &Architecture,
        owner: BlockId,
        list: &[BlockId],
        items: Option<&[StmtId]>,
        k: usize,
    ) {
        if let Some(flat) = self.goto_flats.last() {
            if let Some(inner) = flat.inline.get(&list[k]).cloned() {
                let inner_list = fd.sblocks_ref().block(list[k]).get_list().to_vec();
                self.emit_list_items(fd, arch, list[k], &inner_list, inner.as_deref());
                return;
            }
            if let Some(&at) = flat.hooks.get(&(owner, k)) {
                self.emit_goto_boundary(fd, at);
            }
        }
        self.emit_list_item(fd, arch, list, items, k);
    }

    /// Before statement `at` of the flat being printed (`at` is its length after the last one):
    /// close the regions that end there, then open the ones that start there, outermost first. A
    /// block opens as `'label: {`, a loop as `'label: loop {` and closes with `break 'label;`.
    fn emit_goto_boundary(&mut self, fd: &Funcdata, at: usize) {
        let Some(flat) = self.goto_flats.last() else {
            return;
        };
        let closing = flat.regions.iter().filter(|r| r.end == at).count();
        let opening: Vec<Region> = flat
            .regions
            .iter()
            .filter(|r| r.start == at)
            .copied()
            .collect();
        for _ in 0..closing {
            self.close_goto_region();
        }
        for region in opening {
            let label = self.block_label_name(fd, region.target);
            self.emit.tag_line();
            self.emit
                .print(&format!("'{label}:"), SyntaxHighlight::NoColor);
            if region.kind == RegionKind::Loop {
                self.emit.spaces(1, 0);
                self.emit.print("loop", SyntaxHighlight::KeywordColor);
            }
            let indent = self.emit.open_brace_indent(
                self.lang().kw_open_curly,
                to_emit_brace(self.options.brace_loop),
            );
            self.jump_scopes.push(JumpScope::Region {
                region,
                label,
                indent,
            });
        }
    }

    fn close_goto_region(&mut self) {
        let Some(JumpScope::Region {
            region,
            label,
            indent,
        }) = self.jump_scopes.pop()
        else {
            debug_assert!(false, "a goto region closes over an open loop");
            return;
        };
        if region.kind == RegionKind::Loop {
            self.emit.tag_line();
            let sid = self.emit.begin_statement(&MarkupRef::none());
            self.emit
                .print(self.lang().kw_break, SyntaxHighlight::KeywordColor);
            self.emit.spaces(1, 0);
            self.emit
                .print(&format!("'{label}"), SyntaxHighlight::NoColor);
            self.emit
                .print(self.lang().kw_semicolon, SyntaxHighlight::NoColor);
            self.emit.end_statement(sid);
        }
        self.emit
            .close_brace_indent(self.lang().kw_close_curly, indent);
    }
}
