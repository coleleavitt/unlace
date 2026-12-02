//! (unlace `rustgotoblocks`) Where a Rust render opens the labeled blocks and loops that carry
//! the structurer's gotos.
//!
//! Rust has no `goto`, but `break 'l` leaves the labeled block `'l: { .. }` and `continue 'l`
//! restarts the labeled loop `'l: loop { .. }`. Such a region can only sit in a sequence of
//! statements, so the plan works on the statements a list prints in order: a top list (an `Ls` or
//! `Graph` that is not itself an item of a list) with the `Ls` items it prints inline taken apart
//! ([`Flat`]). A goto's target starts where its front leaf starts, so the goto can jump to a
//! statement of a flat that starts with that leaf. Three cases follow, decided in the lowest flat
//! that holds both:
//!
//! * the goto sits in an earlier statement: a [`RegionKind::Block`] runs from the first statement
//!   holding a goto to the target up to the target's statement, and each goto prints `break 'l`;
//! * the goto sits in the target's statement or a later one: a [`RegionKind::Loop`] runs from the
//!   target's statement through the last statement holding such a goto, ends in `break 'l;`, and
//!   each goto prints `continue 'l`;
//! * no flat holds both (a goto into an `if` arm, a loop body or a switch case from outside it):
//!   the goto keeps its marker.
//!
//! Regions of one flat must nest. A block's start may move earlier and a loop's end later without
//! changing what runs; a block that crosses a loop it cannot be stretched around drops the loop.
//! An unlabeled `break`/`continue` may not leave a labeled block (E0695) and would be captured by
//! a wrapping loop, so the loop it belongs to gets a label when a region lies between them; a
//! `break` with no loop around it drops the region loops that would capture it. No region holds a
//! `try` whose `catch` stays open to the end of the body.
//!
//! The plan reads the goto types off the blocks: `gotonext` rewrites none in a language whose
//! `switch` does not capture `break`. It only places regions. The printer decides each goto when
//! it prints it, by the regions open around it, so a goto printed outside every region of its
//! target keeps its marker.

use std::collections::{BTreeMap, BTreeSet};

use crate::block::{BlockGraph, BlockType, block_flags};
use crate::context::BlockId;

/// What a region prints as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RegionKind {
    /// `'l: { .. }`, ending where the target starts: its gotos print `break 'l`.
    Block,
    /// `'l: loop { .. break 'l; }`, starting at the target: its gotos print `continue 'l`.
    Loop,
}

/// One labeled block or loop over the statements `start..end` of a flat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub kind: RegionKind,
    /// The front leaf of the goto target, whose label names the region.
    pub target: BlockId,
    pub start: usize,
    pub end: usize,
}

/// A construct open around the statement being printed, as a Rust jump sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JumpScope {
    /// A region of the plan: its label and the indent id of its brace.
    Region {
        region: Region,
        label: String,
        indent: i32,
    },
    /// A loop of the structured tree, with its label when the plan gives it one.
    Loop(Option<String>),
}

/// The statements a top list prints in order, and the regions over them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flat {
    /// Statement `i` is item `k` of `list`: the top list or an `Ls` it prints inline.
    pub statements: Vec<(BlockId, usize)>,
    /// Each `Ls` printed inline: its statements `start..end`.
    pub inline: BTreeMap<BlockId, (usize, usize)>,
    /// Outermost first among the regions that open at one statement.
    pub regions: Vec<Region>,
}

impl Flat {
    /// The first statement of item `k` of `list`.
    pub fn start_of(&self, list: BlockId, k: usize, sb: &BlockGraph) -> Option<usize> {
        match sb.block(list).get_list().get(k) {
            Some(item) if self.inline.contains_key(item) => Some(self.inline[item].0),
            Some(_) => self.statements.iter().position(|&s| s == (list, k)),
            None => None,
        }
    }
}

/// The regions of one function body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GotoPlan {
    /// The flats that have regions, by top list.
    flats: BTreeMap<BlockId, Flat>,
    /// The loops whose own `break`/`continue` leaves through a region, so they print a label.
    labeled_loops: BTreeSet<BlockId>,
}

impl GotoPlan {
    /// The flat of the top list `list`, when it has regions.
    pub fn flat(&self, list: BlockId) -> Option<&Flat> {
        self.flats.get(&list)
    }

    /// Whether the loop block `blk` prints with a label.
    pub fn loop_labeled(&self, blk: BlockId) -> bool {
        self.labeled_loops.contains(&blk)
    }
}

fn is_list(sb: &BlockGraph, blk: BlockId) -> bool {
    matches!(sb.block(blk).get_type(), BlockType::Ls | BlockType::Graph)
}

fn is_loop(sb: &BlockGraph, blk: BlockId) -> bool {
    matches!(
        sb.block(blk).get_type(),
        BlockType::WhileDo | BlockType::DoWhile | BlockType::InfLoop
    )
}

/// A jump a block prints: a goto to a target, or a `break`/`continue`.
enum Jump {
    Goto(BlockId),
    Exit,
}

fn jump(gototype: u32, target: BlockId) -> Jump {
    if gototype == block_flags::f_break_goto || gototype == block_flags::f_continue_goto {
        Jump::Exit
    } else {
        Jump::Goto(target)
    }
}

/// The jumps `blk` prints itself, as the Rust printers print them.
fn jumps(sb: &BlockGraph, blk: BlockId) -> Vec<Jump> {
    let block = sb.block(blk);
    match block.get_type() {
        BlockType::Goto => block
            .get_goto_target()
            .map(|t| jump(block.get_goto_type(), t))
            .into_iter()
            .collect(),
        BlockType::If => block
            .get_if_goto_target()
            .map(|t| jump(block.get_if_goto_type(), t))
            .into_iter()
            .collect(),
        // A `match` arm that leaves the switch prints nothing (`emit_match_arm_rust`).
        BlockType::Switch => block
            .switch_caseblocks()
            .iter()
            .filter(|c| c.gototype != 0 && c.gototype != block_flags::f_break_goto)
            .map(|c| jump(c.gototype, c.block))
            .collect(),
        _ => Vec::new(),
    }
}

/// The structured tree: parent links, the blocks that print jumps, and the flats.
struct Tree<'a> {
    sb: &'a BlockGraph,
    /// Each block's parent and its index among the parent's components.
    parent: BTreeMap<BlockId, (BlockId, usize)>,
    /// `(block printing the goto, its target)`.
    gotos: Vec<(BlockId, BlockId)>,
    /// Blocks printing an unlabeled `break` or `continue`.
    exits: Vec<BlockId>,
    /// The lists (`Ls`, `Graph`).
    lists: Vec<BlockId>,
    /// Each top list's flat, without regions.
    flats: BTreeMap<BlockId, Flat>,
    /// The top list each list's statements print in.
    top: BTreeMap<BlockId, BlockId>,
}

impl<'a> Tree<'a> {
    fn walk(sb: &'a BlockGraph, root: BlockId) -> Tree<'a> {
        let mut tree = Tree {
            sb,
            parent: BTreeMap::new(),
            gotos: Vec::new(),
            exits: Vec::new(),
            lists: Vec::new(),
            flats: BTreeMap::new(),
            top: BTreeMap::new(),
        };
        let mut stack = vec![root];
        while let Some(blk) = stack.pop() {
            for j in jumps(sb, blk) {
                match j {
                    Jump::Goto(target) => tree.gotos.push((blk, target)),
                    Jump::Exit => tree.exits.push(blk),
                }
            }
            if matches!(sb.block(blk).get_type(), BlockType::Copy | BlockType::Basic) {
                continue;
            }
            if is_list(sb, blk) {
                tree.lists.push(blk);
            }
            for (k, &child) in sb.block(blk).get_list().iter().enumerate() {
                tree.parent.insert(child, (blk, k));
                stack.push(child);
            }
        }
        tree
    }

    /// Whether `blk` is a non-empty `Ls` its parent list prints inline.
    fn inline(&self, blk: BlockId) -> bool {
        let block = self.sb.block(blk);
        block.get_type() == BlockType::Ls
            && !block.get_list().is_empty()
            && self
                .parent
                .get(&blk)
                .is_some_and(|&(p, _)| is_list(self.sb, p))
    }

    /// The top list `list`'s statements print in, building its flat on first use.
    fn top_of(&mut self, list: BlockId) -> BlockId {
        if let Some(&top) = self.top.get(&list) {
            return top;
        }
        let mut top = list;
        while self.inline(top) {
            top = self.parent[&top].0;
        }
        let mut flat = Flat::default();
        self.flatten(top, &mut flat);
        for &l in flat.inline.keys() {
            self.top.insert(l, top);
        }
        self.top.insert(top, top);
        self.flats.insert(top, flat);
        self.top[&list]
    }

    fn flatten(&self, list: BlockId, flat: &mut Flat) {
        for (k, &item) in self.sb.block(list).get_list().iter().enumerate() {
            if self.inline(item) {
                let start = flat.statements.len();
                self.flatten(item, flat);
                flat.inline.insert(item, (start, flat.statements.len()));
            } else {
                flat.statements.push((list, k));
            }
        }
    }

    /// Each ancestor of `blk` (and `blk` itself), with the index of the component holding
    /// `blk` (`usize::MAX` for `blk`).
    fn ancestors(&self, blk: BlockId) -> BTreeMap<BlockId, usize> {
        let mut out = BTreeMap::from([(blk, usize::MAX)]);
        let mut cur = blk;
        while let Some(&(p, k)) = self.parent.get(&cur) {
            out.insert(p, k);
            cur = p;
        }
        out
    }

    fn depth(&self, mut blk: BlockId) -> usize {
        let mut d = 0;
        while let Some(&(p, _)) = self.parent.get(&blk) {
            d += 1;
            blk = p;
        }
        d
    }

    fn innermost_loop(&self, blk: BlockId) -> Option<BlockId> {
        let mut cur = blk;
        while let Some(&(p, _)) = self.parent.get(&cur) {
            if is_loop(self.sb, p) {
                return Some(p);
            }
            cur = p;
        }
        None
    }

    /// The statement of `top`'s flat that holds `blk`, a descendant of `top`.
    fn statement_holding(&mut self, top: BlockId, blk: BlockId) -> Option<usize> {
        let mut cur = blk;
        while let Some(&(p, k)) = self.parent.get(&cur) {
            if is_list(self.sb, p) && self.top_of(p) == top {
                return self.flats[&top].start_of(p, k, self.sb);
            }
            cur = p;
        }
        None
    }

    /// Where the goto from `src` to the leaf `target` resolves: the top list, the target's
    /// statement and the statement holding the goto; `None` for a goto into a statement that does
    /// not hold it.
    fn resolve(&mut self, src: BlockId, target: BlockId) -> Option<(BlockId, usize, usize)> {
        let holders = self.ancestors(src);
        let mut cur = target;
        // The lowest list of the inline run the walk is in, with the index of the item holding
        // the target.
        let mut run: Option<(BlockId, usize)> = None;
        loop {
            let &(p, i) = self.parent.get(&cur)?;
            if !is_list(self.sb, p) {
                if i != 0 {
                    return None;
                }
                run = None;
                cur = p;
                continue;
            }
            if !self.inline(cur) {
                run = Some((p, i));
            }
            let (low, k) = run?;
            let top = self.top_of(p);
            let at = self.flats[&top].start_of(low, k, self.sb)?;
            if holders.contains_key(&p) {
                let from = self.statement_holding(top, src)?;
                return Some((top, at, from));
            }
            // Past a list that does not hold the goto, the target must start it; an inline
            // list's statements stay statements of its top list.
            if !self.inline(p) && at != 0 {
                return None;
            }
            cur = p;
        }
    }
}

/// Make the regions of one flat nest: a block's start moves earlier, a loop's end later, and a
/// loop a block crosses with neither possible is dropped.
fn nest(regions: &mut Vec<Region>) {
    loop {
        let mut changed = false;
        'pairs: for x in 0..regions.len() {
            for y in 0..regions.len() {
                let (a, b) = (regions[x], regions[y]);
                if !(a.start < b.start && b.start < a.end && a.end < b.end) {
                    continue;
                }
                if b.kind == RegionKind::Block {
                    regions[y].start = a.start;
                } else if a.kind == RegionKind::Loop {
                    regions[x].end = b.end;
                } else {
                    regions.remove(y);
                }
                changed = true;
                break 'pairs;
            }
        }
        if !changed {
            break;
        }
    }
    // Outermost first among regions opening together: the longer one, a block around a loop.
    regions.sort_by(|a, b| {
        a.start
            .cmp(&b.start)
            .then(b.end.cmp(&a.end))
            .then(a.kind.cmp(&b.kind))
    });
}

/// The plan for the structured tree under `root`. `blocks` allows labeled blocks and `loops`
/// labeled loops (the language's `labeled_block_break` and `labeled_loop_break`).
/// `opens_catch` says whether a list prints a `catch` that stays open to the end of the body; no
/// region holds one.
pub fn plan(
    sb: &BlockGraph,
    root: BlockId,
    blocks: bool,
    loops: bool,
    opens_catch: &dyn Fn(BlockId) -> bool,
) -> GotoPlan {
    let mut tree = Tree::walk(sb, root);
    if tree.gotos.is_empty() {
        return GotoPlan::default();
    }
    // (top list, target) -> (first statement holding a goto, target's statement).
    let mut forward: BTreeMap<(BlockId, BlockId), (usize, usize)> = BTreeMap::new();
    // target -> (depth, top list, target's statement, last statement holding a goto), at the
    // outermost top list.
    let mut backward: BTreeMap<BlockId, (usize, BlockId, usize, usize)> = BTreeMap::new();
    for (src, target) in std::mem::take(&mut tree.gotos) {
        let Some(leaf) = sb.get_front_leaf(target) else {
            continue;
        };
        let Some((top, at, from)) = tree.resolve(src, leaf) else {
            continue;
        };
        if from < at {
            if blocks {
                let e = forward.entry((top, leaf)).or_insert((from, at));
                e.0 = e.0.min(from);
            }
        } else if loops {
            let depth = tree.depth(top);
            let e = backward.entry(leaf).or_insert((depth, top, at, from));
            if depth < e.0 {
                *e = (depth, top, at, from);
            } else if depth == e.0 {
                e.3 = e.3.max(from);
            }
        }
    }
    let mut regions: BTreeMap<BlockId, Vec<Region>> = BTreeMap::new();
    for ((top, target), (start, end)) in forward {
        regions.entry(top).or_default().push(Region {
            kind: RegionKind::Block,
            target,
            start,
            end,
        });
    }
    for (target, (_, top, start, last)) in backward {
        regions.entry(top).or_default().push(Region {
            kind: RegionKind::Loop,
            target,
            start,
            end: last + 1,
        });
    }
    let mut flats = BTreeMap::new();
    for (top, mut list) in regions {
        nest(&mut list);
        let mut flat = tree.flats[&top].clone();
        flat.regions = list;
        flats.insert(top, flat);
    }
    for list in std::mem::take(&mut tree.lists) {
        if flats.is_empty() || !opens_catch(list) {
            continue;
        }
        for (&top, flat) in flats.iter_mut() {
            if let Some(at) = tree.statement_holding(top, list) {
                flat.regions.retain(|r| !(r.start <= at && at < r.end));
            }
        }
    }
    let mut labeled_loops = BTreeSet::new();
    for exit in std::mem::take(&mut tree.exits) {
        let Some(owner) = tree.innermost_loop(exit) else {
            // No loop to name: a region's `loop` would capture the jump, so it goes.
            for (&top, flat) in flats.iter_mut() {
                if let Some(at) = tree.statement_holding(top, exit) {
                    flat.regions
                        .retain(|r| r.kind == RegionKind::Block || !(r.start <= at && at < r.end));
                }
            }
            continue;
        };
        let crosses = flats.iter().any(|(&top, flat)| {
            tree.innermost_loop(top) == Some(owner)
                && tree
                    .statement_holding(top, exit)
                    .is_some_and(|at| flat.regions.iter().any(|r| r.start <= at && at < r.end))
        });
        if crosses {
            labeled_loops.insert(owner);
        }
    }
    flats.retain(|_, flat| !flat.regions.is_empty());
    GotoPlan {
        flats,
        labeled_loops,
    }
}
