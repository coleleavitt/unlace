//! MSVC x64 try-range split scoring (IDA `eh34`: `get_epilog_split_eas`,
//! `AFTER CALL SPLIT`, `test_split_range`, `record_split_test_results`).
//!
//! A try range can be cut at an epilog or just after a call. IDA test-builds each
//! cut, scores it by how many states the cut would hide, and keeps the lowest
//! score; the catch continuation edges then move to the winner. This module is the
//! pure part of that search: candidate collection and selection over plain
//! addresses, with the test build supplied by the caller. It is not yet wired
//! into the lifter (see notes/ida-msvc-eh.md section 4, steps 3-4).

/// Upper bound on candidates scored for one try range (bounds the test-build work).
pub const MAX_MSVC_SPLIT_CANDIDATES: usize = 256;

/// The half-open try range `[start, end)` that a split is taken inside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsvcTryRange {
    pub start: u64,
    pub end: u64,
}

/// Where a candidate cut came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MsvcSplitKind {
    /// Start of an epilog inside the try range.
    Epilog,
    /// The address immediately after a call inside the try range.
    AfterCall,
}

/// One address the try range may be cut at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsvcSplitCandidate {
    pub addr: u64,
    pub kind: MsvcSplitKind,
}

/// The winning cut and the number of states its test build hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsvcSplitScore {
    pub candidate: MsvcSplitCandidate,
    pub hidden_states: usize,
}

/// Collect the cut points strictly inside `range`, in ascending address order.
///
/// An address reached both as an epilog and as an after-call point keeps the
/// `Epilog` kind. At most `MAX_MSVC_SPLIT_CANDIDATES` lowest addresses are kept.
/// An empty or inverted range yields no candidates.
pub fn msvc_split_candidates(
    range: MsvcTryRange,
    epilogs: &[u64],
    after_calls: &[u64],
) -> Vec<MsvcSplitCandidate> {
    if range.start >= range.end {
        return Vec::new();
    }
    let mut by_addr = std::collections::BTreeMap::new();
    for &addr in epilogs {
        by_addr.entry(addr).or_insert(MsvcSplitKind::Epilog);
    }
    for &addr in after_calls {
        by_addr.entry(addr).or_insert(MsvcSplitKind::AfterCall);
    }
    by_addr
        .into_iter()
        .filter(|&(addr, _)| range.start < addr && addr < range.end)
        .take(MAX_MSVC_SPLIT_CANDIDATES)
        .map(|(addr, kind)| MsvcSplitCandidate { addr, kind })
        .collect()
}

/// Score each candidate with `hidden_states` (the test build) and return the lowest.
///
/// Ties keep the candidate seen first, so the lowest address wins among equal scores
/// when the input is in address order (as `msvc_split_candidates` returns it).
/// `hidden_states` is called exactly once per candidate. Returns `None` for no candidates.
pub fn msvc_best_split(
    candidates: &[MsvcSplitCandidate],
    mut hidden_states: impl FnMut(u64) -> usize,
) -> Option<MsvcSplitScore> {
    let mut best: Option<MsvcSplitScore> = None;
    for &candidate in candidates {
        let score = hidden_states(candidate.addr);
        let improves = match best {
            None => true,
            Some(current) => score < current.hidden_states,
        };
        if improves {
            best = Some(MsvcSplitScore {
                candidate,
                hidden_states: score,
            });
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(start: u64, end: u64) -> MsvcTryRange {
        MsvcTryRange { start, end }
    }

    #[test]
    fn candidates_are_strictly_inside_the_range() {
        let got = msvc_split_candidates(range(0x100, 0x200), &[0x100, 0x150, 0x200, 0x300], &[]);
        assert_eq!(
            got,
            vec![MsvcSplitCandidate {
                addr: 0x150,
                kind: MsvcSplitKind::Epilog
            }]
        );
    }

    #[test]
    fn epilog_kind_wins_over_after_call_at_the_same_address() {
        let got = msvc_split_candidates(range(0x100, 0x200), &[0x150], &[0x150, 0x170]);
        assert_eq!(
            got,
            vec![
                MsvcSplitCandidate {
                    addr: 0x150,
                    kind: MsvcSplitKind::Epilog
                },
                MsvcSplitCandidate {
                    addr: 0x170,
                    kind: MsvcSplitKind::AfterCall
                },
            ]
        );
    }

    #[test]
    fn candidates_are_sorted_and_deduplicated() {
        let got = msvc_split_candidates(range(0, 0x100), &[0x80, 0x20], &[0x80, 0x40, 0x20]);
        let addrs: Vec<u64> = got.iter().map(|c| c.addr).collect();
        assert_eq!(addrs, vec![0x20, 0x40, 0x80]);
    }

    #[test]
    fn candidate_count_is_capped() {
        let after: Vec<u64> = (1..=1000u64).collect();
        let got = msvc_split_candidates(range(0, 10_000), &[], &after);
        assert_eq!(got.len(), MAX_MSVC_SPLIT_CANDIDATES);
        assert_eq!(got.first().map(|c| c.addr), Some(1));
    }

    #[test]
    fn inverted_or_empty_range_has_no_candidates() {
        assert!(msvc_split_candidates(range(0x200, 0x100), &[0x150], &[0x150]).is_empty());
        assert!(msvc_split_candidates(range(0x100, 0x100), &[0x100], &[]).is_empty());
    }

    #[test]
    fn best_split_takes_the_lowest_score() {
        let cands = msvc_split_candidates(range(0, 0x100), &[0x10, 0x20, 0x30], &[]);
        let scores = |addr: u64| match addr {
            0x10 => 4,
            0x20 => 1,
            0x30 => 3,
            _ => unreachable!("unexpected candidate"),
        };
        let best = msvc_best_split(&cands, scores).expect("three candidates");
        assert_eq!(best.candidate.addr, 0x20);
        assert_eq!(best.hidden_states, 1);
    }

    #[test]
    fn best_split_ties_go_to_the_lowest_address() {
        let cands = msvc_split_candidates(range(0, 0x100), &[0x40, 0x10, 0x80], &[]);
        let best = msvc_best_split(&cands, |_| 2).expect("three candidates");
        assert_eq!(best.candidate.addr, 0x10);
        assert_eq!(best.hidden_states, 2);
    }

    #[test]
    fn best_split_scores_each_candidate_once() {
        let cands = msvc_split_candidates(range(0, 0x100), &[], &[0x10, 0x20, 0x30]);
        let mut calls = 0usize;
        let _ = msvc_best_split(&cands, |_| {
            calls += 1;
            0
        });
        assert_eq!(calls, 3);
    }

    #[test]
    fn best_split_of_nothing_is_none() {
        assert_eq!(msvc_best_split(&[], |_| 0), None);
    }
}
