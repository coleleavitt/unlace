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
}
