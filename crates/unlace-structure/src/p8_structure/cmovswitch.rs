//! (unlace `cmovswitch`) Recovers a `switch` from a cmov cascade.
//!
//! GCC -O2 lowers a small dense switch (`switch (x % 4)`) to a `cmp`/`cmov` cascade rather than a
//! jump table. Structuring renders that as a run of flat `if (x == K) { dst = valK; }` nodes: one
//! discriminant, one destination, one case value per node. This module finds such runs in a flat
//! list of structured nodes and splices each run into one switch node.
//!
//! The module is generic over the node type, the discriminant and the destination: the caller says
//! which nodes are cmov tests (`classify`) and how to build the switch from a run (`make_switch`).
//! That keeps the run rules here, and the ctree representation with the caller. The caller recurses
//! into child lists before it calls in, as the archived pass did.
//!
//! Run rules: a run is at least `MIN_CMOV_CASES` consecutive tests with the same discriminant and
//! the same destination. A case value that repeats inside a run ends the run, because a C switch
//! cannot repeat a case label. Runs are found left to right and collapsed until none is left.

/// The fewest cmov tests that justify a switch.
pub const MIN_CMOV_CASES: usize = 3;

/// One cmov-style test: `if (discriminant == value) { dest = ...; }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmovTest<D, W> {
    /// The expression the test compares.
    pub discriminant: D,
    /// The constant the test compares against.
    pub value: u64,
    /// The destination the test's single assignment writes.
    pub dest: W,
}

/// A run of cmov tests that folds into one switch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CmovRun<D> {
    /// Index of the first test in the list.
    pub start: usize,
    /// Number of tests in the run; always `values.len()`.
    pub len: usize,
    /// The shared discriminant.
    pub discriminant: D,
    /// The case values, in list order, all distinct.
    pub values: Vec<u64>,
}

/// Finds the first run of at least `MIN_CMOV_CASES` tests in `tests`. `None` entries are nodes that
/// are not cmov tests and always end a run.
pub fn find_cmov_run<D: PartialEq + Clone, W: PartialEq>(
    tests: &[Option<CmovTest<D, W>>],
) -> Option<CmovRun<D>> {
    let len = tests.len();
    let mut i = 0;
    while i < len {
        let Some(first) = &tests[i] else {
            i += 1;
            continue;
        };
        let mut values = vec![first.value];
        let mut j = i + 1;
        while j < len {
            let Some(next) = &tests[j] else {
                break;
            };
            if next.discriminant != first.discriminant
                || next.dest != first.dest
                || values.contains(&next.value)
            {
                break;
            }
            values.push(next.value);
            j += 1;
        }
        if values.len() >= MIN_CMOV_CASES {
            return Some(CmovRun {
                start: i,
                len: values.len(),
                discriminant: first.discriminant.clone(),
                values,
            });
        }
        i = j;
    }
    None
}

/// Collapses every cmov run in `nodes` into the node `make_switch` builds from it.
///
/// `classify` returns the cmov test a node is, if it is one. `make_switch` gets the run and the
/// nodes it replaces, in list order, and returns the switch node that takes their place. Each
/// collapse removes at least `MIN_CMOV_CASES` classified nodes and adds one that `classify` must
/// not classify, so the loop ends.
pub fn collapse_cmov_runs<N, D, W, C, F>(
    mut nodes: Vec<N>,
    classify: C,
    mut make_switch: F,
) -> Vec<N>
where
    D: PartialEq + Clone,
    W: PartialEq,
    C: Fn(&N) -> Option<CmovTest<D, W>>,
    F: FnMut(CmovRun<D>, Vec<N>) -> N,
{
    loop {
        let tests: Vec<Option<CmovTest<D, W>>> = nodes.iter().map(&classify).collect();
        let Some(run) = find_cmov_run(&tests) else {
            break;
        };
        let start = run.start;
        let end = start + run.len;
        let replaced: Vec<N> = nodes.drain(start..end).collect();
        let switch = make_switch(run, replaced);
        nodes.insert(start, switch);
    }
    nodes
}

/// One link of a clang-style cmov chain: after the link, the chain's value is `value` when
/// the discriminant (masked) equals `key`, and the previous value otherwise. A `!=` test is the
/// same link with its polarity inverted by the caller.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainLink {
    /// The masked discriminant value the link tests for.
    pub key: u64,
    /// The value the chain takes when the discriminant equals `key`.
    pub value: u64,
}

/// A chain folded to a switch: `arms` are the `(key, value)` cases in link order and `default`
/// is the value for every discriminant no link matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainSwitch {
    /// The case values, one per link, in link order.
    pub arms: Vec<(u64, u64)>,
    /// The value before the first link, which every unmatched discriminant keeps.
    pub default: u64,
}

/// Folds a cmov chain into a switch on `x & mask`. `start` is the chain's value before its first
/// link, and `links` apply in order, so the last link whose key matches decides the value.
///
/// Returns `None` unless the switch is exact: `mask` must be `2^k - 1` with at most 256 values,
/// every key must lie inside it, and no key may repeat (a C switch cannot repeat a label, and a
/// repeated key would need the last-link-wins order a switch does not keep). With distinct keys
/// the chain is exactly `switch (x & mask) { case key: value; default: start }`, so the fold
/// needs no simulation beyond that check.
pub fn fold_chain(start: u64, links: &[ChainLink], mask: u64) -> Option<ChainSwitch> {
    let domain = mask.checked_add(1)?;
    if domain > 256 || !domain.is_power_of_two() {
        return None;
    }
    let mut seen = Vec::with_capacity(links.len());
    for link in links {
        if link.key > mask || seen.contains(&link.key) {
            return None;
        }
        seen.push(link.key);
    }
    Some(ChainSwitch {
        arms: links.iter().map(|l| (l.key, l.value)).collect(),
        default: start,
    })
}

/// How a clang cmov-chain link's `then` arm sets the link's destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkThen<V> {
    /// `d = value;`: a constant, carried as the caller's handle for it.
    Const(V),
    /// `d = prev;`: the previous link's destination.
    Prev,
}

/// One link as the printer reads it from the tree: `d = setup; if (x == key) d = then;` when
/// `eq`, `if (x != key) d = then;` otherwise. `V` is the caller's handle for a constant value
/// (the `COPY` op that carries it), so the fold never needs the numbers themselves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawLink<V> {
    /// The constant the discriminant is compared with.
    pub key: u64,
    /// The printed test is `x == key` (otherwise `x != key`).
    pub eq: bool,
    /// The constant the link's destination is set to before the test.
    pub setup: V,
    /// What the test's body sets the destination to.
    pub then: LinkThen<V>,
}

/// A chain of links folded to a switch: `switch (x) { case key: dest = value; ... default: dest =
/// default; }`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainFold<V> {
    /// The case value and the value the destination takes for it, in link order.
    pub arms: Vec<(u64, V)>,
    /// The value for every discriminant no link matches.
    pub default: V,
}

/// Folds the links of a clang cmov chain, in order, into a switch.
///
/// The first link has a constant `then`: `d = c; if (x == K) d = t;` is `x == K ? t : c`, and
/// `d = c; if (x != K) d = t;` is `x == K ? c : t`. Every later link reads the previous link's
/// destination in a `!=` test, `d2 = c2; if (x != K2) d2 = d1;`, which is `x == K2 ? c2 : d1`.
/// A later link with an `==` test or a constant `then` does not extend the chain, so it gives
/// `None`. So does a chain shorter than `MIN_CMOV_CASES` links.
///
/// The keys must be distinct. Then the nested conditionals are exactly one switch on the
/// discriminant, whatever its range: the link whose key matches is the only one that sets a value of
/// its own, and every other link passes the previous value on. (A repeated key would need the
/// last-link-wins order a switch does not keep.)
pub fn fold_raw_chain<V: Clone>(links: &[RawLink<V>]) -> Option<ChainFold<V>> {
    if links.len() < MIN_CMOV_CASES {
        return None;
    }
    let mut arms: Vec<(u64, V)> = Vec::with_capacity(links.len());
    let mut default = None;
    for (index, link) in links.iter().enumerate() {
        if arms.iter().any(|(key, _)| *key == link.key) {
            return None;
        }
        match (&link.then, index) {
            (LinkThen::Const(then), 0) => {
                if link.eq {
                    default = Some(link.setup.clone());
                    arms.push((link.key, then.clone()));
                } else {
                    default = Some(then.clone());
                    arms.push((link.key, link.setup.clone()));
                }
            }
            (LinkThen::Prev, 1..) if !link.eq => arms.push((link.key, link.setup.clone())),
            _ => return None,
        }
    }
    Some(ChainFold {
        arms,
        default: default?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cm(d: u8, v: u64, w: u8) -> Option<CmovTest<u8, u8>> {
        Some(CmovTest {
            discriminant: d,
            value: v,
            dest: w,
        })
    }

    #[test]
    fn three_tests_on_one_discriminant_and_dest_form_a_run() {
        let tests = vec![cm(1, 0, 5), cm(1, 1, 5), cm(1, 2, 5)];
        let run = find_cmov_run(&tests).expect("a run of three");
        assert_eq!(run.start, 0);
        assert_eq!(run.len, 3);
        assert_eq!(run.discriminant, 1);
        assert_eq!(run.values, vec![0, 1, 2]);
    }

    #[test]
    fn two_tests_are_not_enough() {
        let tests = vec![cm(1, 0, 5), cm(1, 1, 5), None];
        assert_eq!(find_cmov_run(&tests), None);
    }

    #[test]
    fn a_different_destination_ends_the_run() {
        let tests = vec![
            cm(1, 0, 5),
            cm(1, 1, 5),
            cm(1, 2, 6),
            cm(1, 3, 5),
            cm(1, 4, 5),
            cm(1, 5, 5),
        ];
        let run = find_cmov_run(&tests).expect("the second run");
        assert_eq!(run.start, 3);
        assert_eq!(run.values, vec![3, 4, 5]);
    }

    #[test]
    fn a_different_discriminant_ends_the_run() {
        let tests = vec![cm(1, 0, 5), cm(2, 1, 5), cm(2, 2, 5), cm(2, 3, 5)];
        let run = find_cmov_run(&tests).expect("the run on discriminant 2");
        assert_eq!(run.start, 1);
        assert_eq!(run.discriminant, 2);
        assert_eq!(run.values, vec![1, 2, 3]);
    }

    #[test]
    fn a_repeated_case_value_ends_the_run() {
        let short = vec![cm(1, 1, 5), cm(1, 2, 5), cm(1, 2, 5), cm(1, 3, 5)];
        assert_eq!(find_cmov_run(&short), None);

        let long = vec![cm(1, 1, 5), cm(1, 2, 5), cm(1, 3, 5), cm(1, 2, 5)];
        let run = find_cmov_run(&long).expect("the first three");
        assert_eq!(run.start, 0);
        assert_eq!(run.values, vec![1, 2, 3]);
    }

    #[test]
    fn a_non_test_node_splits_the_runs() {
        let tests = vec![cm(1, 0, 5), cm(1, 1, 5), None, cm(1, 2, 5), cm(1, 3, 5)];
        assert_eq!(find_cmov_run(&tests), None);
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Node {
        Cmov { d: u8, v: u64, w: u8 },
        Other(u8),
        Switch(usize),
    }

    fn classify(n: &Node) -> Option<CmovTest<u8, u8>> {
        match n {
            Node::Cmov { d, v, w } => cm(*d, *v, *w),
            _ => None,
        }
    }

    #[test]
    fn collapse_replaces_the_run_and_keeps_the_rest_in_order() {
        let nodes = vec![
            Node::Other(0),
            Node::Cmov { d: 1, v: 0, w: 5 },
            Node::Cmov { d: 1, v: 1, w: 5 },
            Node::Cmov { d: 1, v: 2, w: 5 },
            Node::Other(9),
        ];
        let out = collapse_cmov_runs(nodes, classify, |run, replaced| {
            assert_eq!(run.len, replaced.len());
            Node::Switch(replaced.len())
        });
        assert_eq!(out, vec![Node::Other(0), Node::Switch(3), Node::Other(9)]);
    }

    #[test]
    fn collapse_leaves_short_runs_alone() {
        let nodes = vec![
            Node::Cmov { d: 1, v: 0, w: 5 },
            Node::Cmov { d: 1, v: 1, w: 5 },
        ];
        let out = collapse_cmov_runs(nodes.clone(), classify, |_, _| Node::Switch(0));
        assert_eq!(out, nodes);
    }

    #[test]
    fn fold_chain_matches_the_clang_shape() {
        // x % 4 with r = 44, then 11 for x == 0, 22 for x == 1, 33 for x == 2.
        let links = vec![
            ChainLink { key: 0, value: 11 },
            ChainLink { key: 1, value: 22 },
            ChainLink { key: 2, value: 33 },
        ];
        let sw = fold_chain(44, &links, 3).expect("an exact switch");
        assert_eq!(sw.default, 44);
        assert_eq!(sw.arms, vec![(0, 11), (1, 22), (2, 33)]);
    }

    #[test]
    fn fold_chain_rejects_a_repeated_key() {
        let links = vec![
            ChainLink { key: 1, value: 5 },
            ChainLink { key: 1, value: 6 },
        ];
        assert_eq!(fold_chain(0, &links, 3), None);
    }

    #[test]
    fn fold_chain_rejects_a_key_outside_the_mask() {
        let links = vec![ChainLink { key: 4, value: 5 }];
        assert_eq!(fold_chain(0, &links, 3), None);
    }

    #[test]
    fn fold_chain_needs_a_power_of_two_domain() {
        let links = vec![ChainLink { key: 0, value: 5 }];
        assert_eq!(fold_chain(0, &links, 2), None);
        assert_eq!(fold_chain(0, &links, u64::MAX), None);
    }

    #[test]
    fn fold_chain_accepts_a_wider_mask_with_sparse_keys() {
        let links = vec![
            ChainLink { key: 3, value: 7 },
            ChainLink { key: 9, value: 8 },
            ChainLink { key: 15, value: 9 },
        ];
        let sw = fold_chain(1, &links, 15).expect("an exact switch");
        assert_eq!(sw.arms, vec![(3, 7), (9, 8), (15, 9)]);
        assert_eq!(sw.default, 1);
    }

    #[test]
    fn collapse_handles_two_runs_in_one_list() {
        let mut nodes = Vec::new();
        for v in 0..3 {
            nodes.push(Node::Cmov { d: 1, v, w: 5 });
        }
        nodes.push(Node::Other(7));
        for v in 0..4 {
            nodes.push(Node::Cmov { d: 2, v, w: 6 });
        }
        let out = collapse_cmov_runs(nodes, classify, |run, _| Node::Switch(run.values.len()));
        assert_eq!(out, vec![Node::Switch(3), Node::Other(7), Node::Switch(4)]);
    }

    fn raw(key: u64, eq: bool, setup: u32, then: LinkThen<u32>) -> RawLink<u32> {
        RawLink {
            key,
            eq,
            setup,
            then,
        }
    }

    #[test]
    fn raw_chain_folds_the_clang_shape() {
        // r = 44; if (x == 0) r = 11; v2 = 22; if (x != 1) v2 = r; v1 = 33; if (x != 2) v1 = v2;
        let links = vec![
            raw(0, true, 44, LinkThen::Const(11)),
            raw(1, false, 22, LinkThen::Prev),
            raw(2, false, 33, LinkThen::Prev),
        ];
        let fold = fold_raw_chain(&links).expect("a chain");
        assert_eq!(fold.arms, vec![(0, 11), (1, 22), (2, 33)]);
        assert_eq!(fold.default, 44);
    }

    #[test]
    fn raw_chain_reads_a_not_equal_first_link_with_its_sides_swapped() {
        // v = 5; if (x != 7) v = 9; is 9 unless x == 7.
        let links = vec![
            raw(7, false, 5, LinkThen::Const(9)),
            raw(1, false, 22, LinkThen::Prev),
            raw(2, false, 33, LinkThen::Prev),
        ];
        let fold = fold_raw_chain(&links).expect("a chain");
        assert_eq!(fold.arms, vec![(7, 5), (1, 22), (2, 33)]);
        assert_eq!(fold.default, 9);
    }

    #[test]
    fn raw_chain_rejects_a_repeated_key() {
        let links = vec![
            raw(1, true, 44, LinkThen::Const(11)),
            raw(1, false, 22, LinkThen::Prev),
            raw(2, false, 33, LinkThen::Prev),
        ];
        assert_eq!(fold_raw_chain(&links), None);
    }

    #[test]
    fn raw_chain_rejects_a_later_link_that_is_not_not_equal_prev() {
        let equal = vec![
            raw(0, true, 44, LinkThen::Const(11)),
            raw(1, true, 22, LinkThen::Prev),
            raw(2, false, 33, LinkThen::Prev),
        ];
        assert_eq!(fold_raw_chain(&equal), None);
        let constant = vec![
            raw(0, true, 44, LinkThen::Const(11)),
            raw(1, false, 22, LinkThen::Const(5)),
            raw(2, false, 33, LinkThen::Prev),
        ];
        assert_eq!(fold_raw_chain(&constant), None);
    }

    #[test]
    fn raw_chain_rejects_a_first_link_that_reads_a_previous_value() {
        let links = vec![
            raw(0, false, 44, LinkThen::Prev),
            raw(1, false, 22, LinkThen::Prev),
            raw(2, false, 33, LinkThen::Prev),
        ];
        assert_eq!(fold_raw_chain(&links), None);
    }

    #[test]
    fn raw_chain_needs_three_links() {
        let links = vec![
            raw(0, true, 44, LinkThen::Const(11)),
            raw(1, false, 22, LinkThen::Prev),
        ];
        assert_eq!(fold_raw_chain(&links), None);
    }
}
