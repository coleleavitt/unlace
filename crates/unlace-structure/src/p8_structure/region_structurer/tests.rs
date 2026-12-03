use super::*;
use crate::block::{BlockKind, BlockType, FlowBlock};

fn graph(n: usize, edges: &[(usize, usize)]) -> (BlockGraph, BlockId, Vec<BlockId>) {
    let mut g = BlockGraph::new();
    let root = g.arena.insert(FlowBlock::new_kind(BlockKind::Graph));
    g.root = Some(root);
    let b: Vec<BlockId> = (0..n).map(|_| g.new_block(root)).collect();
    for &(s, d) in edges {
        g.add_edge(b[s], b[d]);
    }
    (g, root, b)
}

fn switch_graph(
    n: usize,
    edges: &[(usize, usize)],
    back: &[usize],
) -> (BlockGraph, BlockId, Vec<BlockId>) {
    let (mut g, root, b) = graph(n, edges);
    for &block in &b[2..] {
        let original = g.arena.insert(FlowBlock::new_kind(BlockKind::Graph));
        *g.block_mut(block).kind_mut() = BlockKind::Copy {
            copy: Some(original),
        };
    }
    g.block_mut(b[2])
        .set_flag(crate::block::block_flags::f_switch_out);
    let flags = crate::block::edge_flags::f_back_edge | crate::block::edge_flags::f_loop_edge;
    for &block in back {
        g.set_out_edge_flag(b[block], 0, flags);
    }
    (g, root, b)
}

fn fold_switch(g: &mut BlockGraph, root: BlockId, b: &[BlockId]) -> Option<BlockId> {
    let copy = |g: &BlockGraph, id: BlockId| match g.block(id).kind() {
        BlockKind::Copy { copy } => copy.unwrap(),
        _ => unreachable!(),
    };
    let head = copy(g, b[2]);
    let maps = (3..b.len())
        .map(|i| ((head, copy(g, b[i])), (i as int4 - 3, false)))
        .collect();
    let mut st =
        RegionStructurer::new(g, root).with_switch_maps([(head, 0)].into_iter().collect(), maps);
    assert!(st.graph.block(b[3]).is_back_edge_out(0));
    if !st.try_switch_cases(b[2]).unwrap() {
        return None;
    }
    (0..g.block(root).get_size())
        .map(|i| g.block(root).get_block(i))
        .find(|&id| g.block(id).get_type() == crate::block::BlockType::Switch)
}

#[test]
fn switch_case_backedges_keep_their_actual_loop_header() {
    for returns_to_switch in [true, false] {
        let destination = if returns_to_switch { 2 } else { 1 };
        let (mut g, root, b) =
            switch_graph(5, &[(0, 1), (1, 2), (2, 3), (2, 4), (3, destination)], &[3]);
        let sw = fold_switch(&mut g, root, &b).unwrap();
        assert_eq!(g.block(sw).size_out(), 1, "{returns_to_switch}");
        assert_eq!(
            g.block(sw).get_out(0),
            if returns_to_switch { sw } else { b[1] }
        );
    }
}

#[test]
fn a_switch_backedge_beside_another_exit_is_not_folded_away() {
    let edges = [(0, 1), (1, 2), (1, 5), (2, 3), (2, 4), (2, 5), (3, 2)];
    let (mut g, root, b) = switch_graph(6, &edges, &[3]);
    assert!(fold_switch(&mut g, root, &b).is_none());
    assert_eq!(g.block(b[3]).get_out(0), b[2]);
    let enclosing = [(0, 1), (1, 2), (1, 5), (2, 3), (2, 4), (2, 5), (3, 1)];
    let (mut g, root, b) = switch_graph(6, &enclosing, &[3]);
    let sw = fold_switch(&mut g, root, &b).unwrap();
    let outs: Vec<_> = (0..g.block(sw).size_out())
        .map(|i| g.block(sw).get_out(i))
        .collect();
    assert!(outs.contains(&b[1]) && outs.contains(&b[5]), "{outs:?}");
}

#[test]
fn a_switch_that_is_its_own_exit_declines_beside_an_outer_continue() {
    let edges = [(0, 1), (1, 2), (2, 3), (2, 4), (2, 5), (3, 2), (4, 1)];
    let (mut g, root, b) = switch_graph(6, &edges, &[3, 4]);
    assert!(fold_switch(&mut g, root, &b).is_none());
    assert_eq!(
        (g.block(b[3]).get_out(0), g.block(b[4]).get_out(0)),
        (b[2], b[1])
    );
}

#[test]
fn a_direct_switch_self_edge_folds_only_without_an_outer_continue() {
    for outer in [false, true] {
        let edges = [
            (0, 1),
            (1, 2),
            (2, 2),
            (2, 3),
            (2, 4),
            (3, if outer { 1 } else { 2 }),
        ];
        let (mut g, root, b) = switch_graph(5, &edges, &[2, 3]);
        let sw = fold_switch(&mut g, root, &b);
        if outer {
            assert!(sw.is_none());
            assert_eq!(
                (g.block(b[2]).get_out(0), g.block(b[3]).get_out(0)),
                (b[2], b[1])
            );
        } else {
            let sw = sw.unwrap();
            assert_eq!((g.block(sw).size_out(), g.block(sw).get_out(0)), (1, sw));
        }
    }
}

#[test]
fn a_case_that_loops_on_itself_is_not_a_continue() {
    let edges = [(0, 1), (1, 2), (2, 3), (2, 4), (3, 3), (4, 5)];
    let (mut g, root, b) = switch_graph(6, &edges, &[3]);
    assert!(fold_switch(&mut g, root, &b).is_none());
    assert_eq!(g.block(b[3]).get_out(0), b[3]);
}

#[test]
fn stranded_component_declines_before_any_fold() {
    let (mut g, root, _) = graph(3, &[(0, 1)]);
    let mut st = RegionStructurer::new(&mut g, root);
    assert!(st.has_stranded_component());
    assert!(!st.structure(None).unwrap());
    assert_eq!(g.block(root).get_size(), 3);
}

#[test]
fn connected_chain_still_structures() {
    let (mut g, root, _) = graph(3, &[(0, 1), (1, 2)]);
    let mut st = RegionStructurer::new(&mut g, root);
    assert!(!st.has_stranded_component());
    assert!(st.structure(None).unwrap());
    assert_eq!(g.block(root).get_size(), 1);
}

#[test]
fn expired_budget_preserves_the_unfolded_graph() {
    let (mut g, root, _) = graph(3, &[(0, 1), (1, 2)]);
    let mut st = RegionStructurer::new(&mut g, root);
    assert!(!st.structure(Some(std::time::Instant::now())).unwrap());
    assert_eq!(g.block(root).get_size(), 3);
}

#[test]
fn pending_absorb_keeps_an_isolated_body_member_live() {
    let (mut g, root, _) = graph(2, &[(0, 1)]);
    let bb = g.arena.insert(FlowBlock::new_kind(BlockKind::Graph));
    let leaf = g.new_block(root);
    *g.block_mut(leaf).kind_mut() = BlockKind::Copy { copy: Some(bb) };
    let mut st = RegionStructurer::new(&mut g, root).with_loop_refine(
        true,
        Vec::new(),
        [(bb, 0x1000)].into_iter().collect(),
    );
    assert!(st.has_stranded_component());
    st.pending_inf_loops.insert(0x2000);
    st.pending_body_addrs
        .insert(0x2000, [0x1000].into_iter().collect());
    assert!(!st.has_stranded_component());
}

#[test]
fn components_by_addr_keeps_every_component_of_a_shared_address() {
    let (mut g, root, b) = graph(4, &[(0, 1), (1, 2), (2, 3)]);
    let bbs: Vec<BlockId> = (0..3)
        .map(|_| g.arena.insert(FlowBlock::new_kind(BlockKind::Graph)))
        .collect();
    for (&leaf, &bb) in b[1..].iter().zip(&bbs) {
        *g.block_mut(leaf).kind_mut() = BlockKind::Copy { copy: Some(bb) };
    }
    let st = RegionStructurer::new(&mut g, root).with_loop_refine(
        true,
        Vec::new(),
        [(bbs[0], 0x20), (bbs[1], 0x10), (bbs[2], 0x20)]
            .into_iter()
            .collect(),
    );
    let by_addr = st.components_by_addr();
    assert_eq!(
        by_addr.into_iter().collect::<Vec<_>>(),
        vec![(0x10, vec![b[2]]), (0x20, vec![b[1], b[3]])],
        "a component with no address is left out"
    );
}

/// (unlace, #1298) Ground-truth source shape for the structurer survey: sequences, if/else
/// and while loops. `lower_root` turns it into the same abstract edge list `graph` takes.
#[derive(Clone, Debug)]
enum SrcShape {
    Basic,
    Seq(Vec<SrcShape>),
    If(Box<SrcShape>, Box<SrcShape>),
    While(Box<SrcShape>),
}

/// Deterministic xorshift64 so a failing seed reproduces exactly.
struct ShapeRng(u64);

impl ShapeRng {
    fn step(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.step() % n
    }
}

fn seeded_rng(seed: u64) -> ShapeRng {
    ShapeRng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
}

fn gen_shape(rng: &mut ShapeRng, depth: u32) -> SrcShape {
    if depth == 0 || rng.below(4) == 0 {
        return SrcShape::Basic;
    }
    match rng.below(3) {
        0 => {
            let n = 2 + rng.below(2);
            SrcShape::Seq((0..n).map(|_| gen_shape(rng, depth - 1)).collect())
        }
        1 => SrcShape::If(
            Box::new(gen_shape(rng, depth - 1)),
            Box::new(gen_shape(rng, depth - 1)),
        ),
        _ => SrcShape::While(Box::new(gen_shape(rng, depth - 1))),
    }
}

/// Block 0 is the entry. Every block is fresh when it is created, so each branch and loop
/// body starts in its own block, and a conditional block gets out 0 (then or body) before
/// out 1 (else or exit), in the order `add_edge` is called.
struct ShapeCfg {
    blocks: usize,
    edges: Vec<(usize, usize)>,
}

impl ShapeCfg {
    fn lower_root(shape: &SrcShape) -> ShapeCfg {
        let mut cfg = ShapeCfg {
            blocks: 1,
            edges: Vec::new(),
        };
        cfg.lower(shape, 0);
        cfg
    }

    fn fresh(&mut self) -> usize {
        self.blocks += 1;
        self.blocks - 1
    }

    /// Lowers `shape` after block `cur` (which has no successor yet) and returns the block
    /// control leaves through.
    fn lower(&mut self, shape: &SrcShape, cur: usize) -> usize {
        match shape {
            SrcShape::Basic => {
                let next = self.fresh();
                self.edges.push((cur, next));
                next
            }
            SrcShape::Seq(items) => items.iter().fold(cur, |at, item| self.lower(item, at)),
            SrcShape::If(then_s, else_s) => {
                let then_entry = self.fresh();
                self.edges.push((cur, then_entry));
                let then_end = self.lower(then_s, then_entry);
                let else_entry = self.fresh();
                self.edges.push((cur, else_entry));
                let else_end = self.lower(else_s, else_entry);
                let join = self.fresh();
                self.edges.push((then_end, join));
                self.edges.push((else_end, join));
                join
            }
            SrcShape::While(body) => {
                let header = self.fresh();
                self.edges.push((cur, header));
                let body_entry = self.fresh();
                self.edges.push((header, body_entry));
                let body_end = self.lower(body, body_entry);
                self.edges.push((body_end, header));
                let exit = self.fresh();
                self.edges.push((header, exit));
                exit
            }
        }
    }
}

#[test]
fn shape_lowering_reaches_every_block_with_at_most_two_exits() {
    for seed in 0u64..64 {
        let cfg = ShapeCfg::lower_root(&gen_shape(&mut seeded_rng(seed), 4));
        let mut seen = vec![false; cfg.blocks];
        seen[0] = true;
        let mut stack = vec![0usize];
        while let Some(at) = stack.pop() {
            for &(_, d) in cfg.edges.iter().filter(|e| e.0 == at) {
                if !seen[d] {
                    seen[d] = true;
                    stack.push(d);
                }
            }
        }
        assert!(seen.iter().all(|&s| s), "seed {seed}: unreachable block");
        for b in 0..cfg.blocks {
            let outs = cfg.edges.iter().filter(|e| e.0 == b).count();
            assert!(outs <= 2, "seed {seed}: block {b} has {outs} exits");
        }
    }
}

/// (unlace, #1257) Seeded random CFG for the structurer replay: node 0 is the entry, the last
/// node returns, and every other node jumps to one block or branches to two distinct blocks.
fn random_cfg(rng: &mut ShapeRng) -> Vec<Vec<usize>> {
    let n = 3 + rng.below(6) as usize;
    (0..n)
        .map(|i| {
            if i == n - 1 {
                return Vec::new();
            }
            let pick = |rng: &mut ShapeRng| loop {
                let j = rng.below(n as u64) as usize;
                if j != i {
                    return j;
                }
            };
            let first = pick(rng);
            if rng.below(2) == 0 {
                return vec![first];
            }
            let mut second = pick(rng);
            while second == first {
                second = pick(rng);
            }
            vec![first, second]
        })
        .collect()
}

/// Whether every CFG node is reachable from the entry. The replay takes the tree's first leaf as
/// the entry, so a node the CFG never reaches (the structurer may place it first) is not checked.
fn all_reachable(cfg: &[Vec<usize>]) -> bool {
    let mut seen = vec![false; cfg.len()];
    let mut stack = vec![0usize];
    seen[0] = true;
    while let Some(at) = stack.pop() {
        for &next in &cfg[at] {
            if !seen[next] {
                seen[next] = true;
                stack.push(next);
            }
        }
    }
    seen.iter().all(|&s| s)
}

/// Builds the CFG as a graph of `Copy` leaves (one per node) and returns the copy-original
/// id of each leaf mapped back to its CFG index, so a structured tree can be read back.
fn lower_cfg(
    cfg: &[Vec<usize>],
) -> (
    BlockGraph,
    BlockId,
    std::collections::BTreeMap<BlockId, usize>,
) {
    let mut g = BlockGraph::new();
    let root = g.arena.insert(FlowBlock::new_kind(BlockKind::Graph));
    g.root = Some(root);
    let leaves: Vec<BlockId> = (0..cfg.len()).map(|_| g.new_block(root)).collect();
    for (i, outs) in cfg.iter().enumerate() {
        for &j in outs {
            g.add_edge(leaves[i], leaves[j]);
        }
    }
    let mut origin = std::collections::BTreeMap::new();
    for (i, &leaf) in leaves.iter().enumerate() {
        let original = g.arena.insert(FlowBlock::new_kind(BlockKind::Graph));
        *g.block_mut(leaf).kind_mut() = BlockKind::Copy {
            copy: Some(original),
        };
        origin.insert(original, i);
    }
    (g, root, origin)
}

/// How a replay ended. `Unsupported` marks a structured tree the replay does not model
/// (gotos, switches, do-while, infinite loops, short-circuit conditions); such trees are skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Return,
    Limit,
    Done,
    Unsupported,
}

const TRACE_LIMIT: usize = 64;

/// Replays the CFG itself: one decision per two-way node, taken from `stream` in CFG orientation.
fn run_cfg(cfg: &[Vec<usize>], stream: &[usize]) -> (Vec<usize>, Stop) {
    let mut trace = Vec::new();
    let mut at = 0;
    let mut cursor = 0;
    loop {
        trace.push(at);
        if trace.len() == TRACE_LIMIT {
            return (trace, Stop::Limit);
        }
        match cfg[at].len() {
            0 => return (trace, Stop::Return),
            1 => at = cfg[at][0],
            _ => {
                at = cfg[at][stream[cursor]];
                cursor += 1;
            }
        }
    }
}

/// Replays a structured tree against the same CFG and decision stream. Whether a branch enters
/// its then-clause is decided by the CFG target, not by the edge order the structurer left, so
/// the replay does not depend on how negated conditions were oriented.
struct Replay<'a> {
    g: &'a BlockGraph,
    cfg: &'a [Vec<usize>],
    origin: &'a std::collections::BTreeMap<BlockId, usize>,
    stream: &'a [usize],
    trace: Vec<usize>,
    cursor: usize,
}

impl Replay<'_> {
    fn leaf(&mut self, id: BlockId) -> Result<usize, Stop> {
        let g = self.g;
        if g.block(id).get_type() != BlockType::Copy {
            return Err(Stop::Unsupported);
        }
        let at = match g.block(id).get_copy().and_then(|c| self.origin.get(&c)) {
            Some(&at) => at,
            None => return Err(Stop::Unsupported),
        };
        self.trace.push(at);
        if self.trace.len() == TRACE_LIMIT {
            return Err(Stop::Limit);
        }
        Ok(at)
    }

    fn decide(&mut self) -> Result<usize, Stop> {
        let v = self.stream.get(self.cursor).copied().ok_or(Stop::Limit)?;
        self.cursor += 1;
        Ok(v)
    }

    /// CFG index of the first leaf a subtree executes.
    fn front(&self, id: BlockId) -> Result<usize, Stop> {
        let g = self.g;
        let mut at = id;
        loop {
            match g.block(at).get_type() {
                BlockType::Copy => {
                    return g
                        .block(at)
                        .get_copy()
                        .and_then(|c| self.origin.get(&c).copied())
                        .ok_or(Stop::Unsupported);
                }
                BlockType::Ls | BlockType::If | BlockType::WhileDo
                    if g.block(at).get_size() > 0 =>
                {
                    at = g.block(at).get_block(0);
                }
                _ => return Err(Stop::Unsupported),
            }
        }
    }

    /// Index of the CFG successor that leads into `entry`, if the head has one.
    fn true_index(&self, head: usize, entry: usize) -> Result<usize, Stop> {
        if self.cfg[head].len() != 2 {
            return Err(Stop::Unsupported);
        }
        self.cfg[head]
            .iter()
            .position(|&next| next == entry)
            .ok_or(Stop::Unsupported)
    }

    fn exec(&mut self, id: BlockId) -> Result<(), Stop> {
        let g = self.g;
        match g.block(id).get_type() {
            BlockType::Copy => {
                let at = self.leaf(id)?;
                match self.cfg[at].len() {
                    0 => Err(Stop::Return),
                    1 => Ok(()),
                    _ => Err(Stop::Unsupported),
                }
            }
            BlockType::Ls => {
                for i in 0..g.block(id).get_size() {
                    self.exec(g.block(id).get_block(i))?;
                }
                Ok(())
            }
            BlockType::If => {
                if let BlockKind::If {
                    gototarget: Some(_),
                    ..
                } = g.block(id).kind()
                {
                    return Err(Stop::Unsupported);
                }
                let n = g.block(id).get_size();
                if n != 2 && n != 3 {
                    return Err(Stop::Unsupported);
                }
                let head = self.leaf(g.block(id).get_block(0))?;
                let body = g.block(id).get_block(1);
                let entry = self.front(body)?;
                let true_index = self.true_index(head, entry)?;
                if self.decide()? == true_index {
                    self.exec(body)
                } else if n == 3 {
                    self.exec(g.block(id).get_block(2))
                } else {
                    Ok(())
                }
            }
            BlockType::WhileDo => {
                if g.block(id).get_size() != 2 {
                    return Err(Stop::Unsupported);
                }
                let head = g.block(id).get_block(0);
                let body = g.block(id).get_block(1);
                let entry = self.front(body)?;
                loop {
                    let at = self.leaf(head)?;
                    let true_index = self.true_index(at, entry)?;
                    if self.decide()? != true_index {
                        return Ok(());
                    }
                    self.exec(body)?;
                }
            }
            _ => Err(Stop::Unsupported),
        }
    }
}

/// The four decision streams each CFG is replayed under (CFG orientation).
fn decision_streams(seed: u64) -> Vec<(&'static str, Vec<usize>)> {
    let mut rng = seeded_rng(seed ^ 0xD15C_0DE);
    vec![
        ("all-true", vec![1; TRACE_LIMIT]),
        ("all-false", vec![0; TRACE_LIMIT]),
        ("alternating", (0..TRACE_LIMIT).map(|k| k % 2).collect()),
        (
            "pseudo-random",
            (0..TRACE_LIMIT).map(|_| rng.below(2) as usize).collect(),
        ),
    ]
}

/// Names a structured subtree for failure messages: leaves are `n<cfg index>`.
fn describe(
    g: &BlockGraph,
    id: BlockId,
    origin: &std::collections::BTreeMap<BlockId, usize>,
) -> String {
    let b = g.block(id);
    let name = match b.get_type() {
        BlockType::Copy => {
            return match b.get_copy().and_then(|c| origin.get(&c).copied()) {
                Some(at) => format!("n{at}"),
                None => "?".to_string(),
            };
        }
        BlockType::Ls => "ls",
        BlockType::If => "if",
        BlockType::WhileDo => "while",
        _ => "other",
    };
    let parts: Vec<String> = (0..b.get_size())
        .map(|i| describe(g, b.get_block(i), origin))
        .collect();
    format!("{name}({})", parts.join(", "))
}

/// (unlace, #1257) Random CFGs, structured by the region structurer, must replay to the same
/// block trace as the CFG under every decision stream. Structured trees with gotos or other
/// constructs the replay does not model are skipped, not counted as passes.
#[test]
fn random_cfgs_keep_control_flow() {
    let (mut structured, mut checked) = (0usize, 0usize);
    let mut failures = Vec::new();
    for seed in 0u64..400 {
        let cfg = random_cfg(&mut seeded_rng(seed));
        if !all_reachable(&cfg) {
            continue;
        }
        let (mut g, root, origin) = lower_cfg(&cfg);
        // The structurer expects loop edges labelled first, as the real pipeline does.
        let mut roots = vec![g.block(root).get_block(0)];
        g.structure_loops(root, &mut roots);
        let structured_ok = {
            let mut st = RegionStructurer::new(&mut g, root);
            st.structure(None).unwrap()
        };
        if !structured_ok || g.block(root).get_size() != 1 {
            continue;
        }
        structured += 1;
        let top = g.block(root).get_block(0);
        for (name, stream) in decision_streams(seed) {
            let want = run_cfg(&cfg, &stream);
            let mut replay = Replay {
                g: &g,
                cfg: &cfg,
                origin: &origin,
                stream: &stream,
                trace: Vec::new(),
                cursor: 0,
            };
            let got = match replay.exec(top) {
                Ok(()) => Stop::Done,
                Err(stop) => stop,
            };
            if got == Stop::Unsupported {
                continue;
            }
            checked += 1;
            let have = (replay.trace.clone(), got);
            if have != want {
                failures.push(format!(
                    "seed {seed} stream {name} cfg {cfg:?} tree {}: got {:?}, want {:?}",
                    describe(&g, top, &origin),
                    have,
                    want
                ));
                break;
            }
        }
    }
    eprintln!(
        "random CFGs: {structured}/400 structured, {checked} replays checked, {} mismatched",
        failures.len()
    );
    assert!(checked > 0, "no structured CFG could be replayed");
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
