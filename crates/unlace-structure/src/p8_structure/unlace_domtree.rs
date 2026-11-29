//! Dominator-tree shape facts over a plain successor-list graph.
//!
//! The dominator-walk emitter (issue #1261) needs immediate dominators, back edges, natural
//! loops and merge nodes. This module computes them from `Vec<Vec<usize>>` successor lists so
//! it does not depend on the block graph's arena; the emitter adapts its graph to this shape.
//! Nothing calls it yet: the emitter that consumes it is still to come, behind a default-off
//! option.

use std::collections::BTreeSet;

/// Dominator facts for the nodes reachable from one entry.
///
/// Successor ids outside the graph and duplicate edges are dropped at build time; the order of
/// the remaining successors is kept, so the reverse postorder follows the caller's edge order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnlaceDomTree {
    entry: usize,
    succs: Vec<Vec<usize>>,
    /// Predecessors restricted to reachable nodes.
    preds: Vec<Vec<usize>>,
    idom: Vec<Option<usize>>,
    reachable: Vec<bool>,
    /// Reachable nodes in reverse postorder; the entry is first.
    rpo: Vec<usize>,
}

impl UnlaceDomTree {
    /// Builds the tree for a graph where node `i` has successors `succs[i]`, rooted at `entry`.
    ///
    /// Returns `None` when `entry` is not a node of the graph. Immediate dominators follow
    /// Cooper, Harvey and Kennedy over the reverse postorder.
    pub fn build(succs: Vec<Vec<usize>>, entry: usize) -> Option<Self> {
        let n = succs.len();
        if entry >= n {
            return None;
        }
        let succs: Vec<Vec<usize>> = succs
            .into_iter()
            .map(|targets| {
                let mut seen = BTreeSet::new();
                targets
                    .into_iter()
                    .filter(|&t| t < n && seen.insert(t))
                    .collect::<Vec<usize>>()
            })
            .collect();

        let rpo = reverse_postorder(&succs, entry);
        let mut rpo_pos: Vec<Option<usize>> = vec![None; n];
        for (i, &b) in rpo.iter().enumerate() {
            rpo_pos[b] = Some(i);
        }
        let mut reachable = vec![false; n];
        let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
        for &b in &rpo {
            reachable[b] = true;
            for &s in &succs[b] {
                preds[s].push(b);
            }
        }

        // Cooper-Harvey-Kennedy, indexed by reverse-postorder position. The entry is position 0
        // and dominates itself; every other reachable node has a processed predecessor.
        let m = rpo.len();
        let mut idom_pos: Vec<Option<usize>> = vec![None; m];
        idom_pos[0] = Some(0);
        let mut changed = true;
        while changed {
            changed = false;
            for (i, &b) in rpo.iter().enumerate().skip(1) {
                let mut new_idom: Option<usize> = None;
                for &p in &preds[b] {
                    let Some(pi) = rpo_pos[p] else { continue };
                    if idom_pos[pi].is_none() {
                        continue;
                    }
                    new_idom = Some(match new_idom {
                        None => pi,
                        Some(cur) => intersect(&idom_pos, cur, pi),
                    });
                }
                if new_idom != idom_pos[i] {
                    idom_pos[i] = new_idom;
                    changed = true;
                }
            }
        }

        let mut idom: Vec<Option<usize>> = vec![None; n];
        for (i, &b) in rpo.iter().enumerate().skip(1) {
            idom[b] = idom_pos[i].map(|p| rpo[p]);
        }
        Some(Self {
            entry,
            succs,
            preds,
            idom,
            reachable,
            rpo,
        })
    }

    /// The root the tree was built from.
    pub fn entry(&self) -> usize {
        self.entry
    }

    /// Whether `node` is reachable from the entry.
    pub fn is_reachable(&self, node: usize) -> bool {
        self.reachable.get(node).copied().unwrap_or(false)
    }

    /// The immediate dominator of `node`; `None` for the entry and for unreachable nodes.
    pub fn idom(&self, node: usize) -> Option<usize> {
        self.idom.get(node).copied().flatten()
    }

    /// Reachable nodes in reverse postorder.
    pub fn rpo(&self) -> &[usize] {
        &self.rpo
    }

    /// Whether `dominator` dominates `node`. A node dominates itself; unreachable nodes are
    /// dominated by nothing.
    pub fn dominates(&self, dominator: usize, node: usize) -> bool {
        if !self.is_reachable(node) {
            return false;
        }
        let mut cur = node;
        loop {
            if cur == dominator {
                return true;
            }
            match self.idom(cur) {
                Some(parent) => cur = parent,
                None => return false,
            }
        }
    }

    /// Back edges `(latch, header)`: edges whose target dominates their source. Listed in the
    /// reverse postorder of the latch.
    pub fn back_edges(&self) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        for &b in &self.rpo {
            for &s in &self.succs[b] {
                if self.dominates(s, b) {
                    out.push((b, s));
                }
            }
        }
        out
    }

    /// Loop headers, each once, in the order of their first back edge.
    pub fn loop_headers(&self) -> Vec<usize> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for (_, header) in self.back_edges() {
            if seen.insert(header) {
                out.push(header);
            }
        }
        out
    }

    /// The natural loop of the back edge `latch -> header`: the header plus every node that
    /// reaches the latch without passing through the header. Empty when that edge is not a back
    /// edge.
    pub fn natural_loop(&self, header: usize, latch: usize) -> BTreeSet<usize> {
        let mut body = BTreeSet::new();
        let is_edge = self
            .succs
            .get(latch)
            .is_some_and(|targets| targets.contains(&header));
        if !is_edge || !self.dominates(header, latch) {
            return body;
        }
        body.insert(header);
        let mut stack = vec![latch];
        while let Some(node) = stack.pop() {
            if !body.insert(node) {
                continue;
            }
            stack.extend(self.preds[node].iter().copied());
        }
        body
    }

    /// Merge nodes: reachable nodes with two or more forward predecessors, where a forward
    /// predecessor is one the node does not dominate (so not a back edge). These are the points
    /// where branches rejoin. Listed in reverse postorder.
    pub fn merge_nodes(&self) -> Vec<usize> {
        self.rpo
            .iter()
            .copied()
            .filter(|&b| {
                self.preds[b]
                    .iter()
                    .filter(|&&p| !self.dominates(b, p))
                    .count()
                    >= 2
            })
            .collect()
    }
}

/// Reverse postorder of the nodes reachable from `entry`, by an explicit-stack DFS so deep
/// graphs cannot overflow the call stack. `succs` must already hold only in-range targets.
fn reverse_postorder(succs: &[Vec<usize>], entry: usize) -> Vec<usize> {
    let mut visited = vec![false; succs.len()];
    let mut post = Vec::new();
    let mut stack: Vec<(usize, usize)> = vec![(entry, 0)];
    visited[entry] = true;
    while let Some((node, next)) = stack.pop() {
        if next < succs[node].len() {
            stack.push((node, next + 1));
            let target = succs[node][next];
            if !visited[target] {
                visited[target] = true;
                stack.push((target, 0));
            }
        } else {
            post.push(node);
        }
    }
    post.reverse();
    post
}

/// The common dominator of two reverse-postorder positions, walking the idom chains toward
/// position 0. Only processed positions reach here, so every chain link is `Some`.
fn intersect(idom_pos: &[Option<usize>], mut a: usize, mut b: usize) -> usize {
    while a != b {
        while a > b {
            a = idom_pos[a].unwrap_or(0);
        }
        while b > a {
            b = idom_pos[b].unwrap_or(0);
        }
    }
    a
}

#[cfg(test)]
mod tests;
