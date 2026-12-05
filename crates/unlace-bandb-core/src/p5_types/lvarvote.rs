//! Evidence-weighted type for a local whose uses disagree (unlace `lvarvote`, P5).
//!
//! `get_local_type` (`coreaction_infertypes.rs`) seeds a Varnode's temporary type from
//! the op that writes it and from every op that reads it, and folds those votes by
//! `Datatype::type_order`: the most specific vote wins, and the first one in order
//! wins a tie. A local that a pointer-width store and two integer reads disagree
//! about therefore takes whichever vote is most specific, however few uses back it.
//!
//! Hex-Rays' ballot (original unlace `type_vote/ballot.rs`) decides the same
//! conflict by evidence instead: a candidate with no unknown parts ranks ahead of
//! one with them, then the candidate most of the votes support wins, where a vote
//! supports every candidate it converts to without loss, then the candidate's own
//! vote count, then the first vote seen. The ballot also prefers a pointer when any
//! pointer evidence competes, and gives an integer the signedness most same-width
//! integer votes state.
//!
//! With the option on, `weighted_pick` runs over the same votes the fold sees. It
//! returns `None` when every vote is `type_order`-equal, so a local whose uses agree
//! keeps the fold's type exactly. The original ballot's `not_pointer` evidence hint is
//! not carried here (it is derived from the uses, not from the votes), so a pointer
//! vote wins whenever one competes, and the signedness majority is taken over the
//! same-width integer votes alone.
//!
//! Gated by the registered option [`LvarVote`] (option `lvarvote on|off`, shipped
//! `off`); with the option off nothing in this module is reachable.

use std::rc::Rc;

use crate::dtype::{Datatype, type_metatype};

crate::unlace_flag!(
    /// (unlace `lvarvote`) A local whose reads and writes disagree takes the type
    /// most of its votes support (`p5_types/lvarvote.rs`). Default off.
    LvarVote,
    "lvarvote",
    "evidence-weighted local vote",
    unset: false,
    shipped: false
);

/// The winning vote for a local whose votes disagree, or `None` when they all agree
/// (`type_order` 0 against the first vote), so the caller keeps the fold's type.
pub fn weighted_pick(votes: &[Rc<Datatype>]) -> Option<Rc<Datatype>> {
    let first = votes.first()?;
    if votes.iter().all(|t| t.type_order(first).ok() == Some(0)) {
        return None;
    }
    // Group the votes into distinct types: (index of the first vote, vote count).
    let mut groups: Vec<(usize, i32)> = Vec::new();
    for (i, t) in votes.iter().enumerate() {
        match groups
            .iter_mut()
            .find(|(g, _)| votes[*g].type_order(t).ok() == Some(0))
        {
            Some(group) => group.1 += 1,
            None => groups.push((i, 1)),
        }
    }
    let penalty = |g: usize| u32::from(votes[g].get_metatype() == type_metatype::TYPE_UNKNOWN);
    let best = groups.iter().map(|&(g, _)| penalty(g)).min()?;
    let mut class: Vec<(usize, i32)> = groups
        .iter()
        .copied()
        .filter(|&(g, _)| penalty(g) == best)
        .collect();
    // Pointer-first: when any pointer group competes, only pointer groups stay in the ballot.
    if class.iter().any(|&(g, _)| is_pointer(&votes[g])) {
        class.retain(|&(g, _)| is_pointer(&votes[g]));
    }
    // Float-first: a float vote comes from an op that only reads floats (`FLOAT_ADD`, a float
    // compare, a conversion), while the integer votes on the same bits come from ops that read
    // any bits (`AND`, `XOR`, a `movq` copy). Counting the integer votes together (they
    // support one another) let them outvote the float and turned a `double` parameter into
    // `unsigned long`. A pointer vote still outranks it (see above).
    if !class.iter().any(|&(g, _)| is_pointer(&votes[g]))
        && class.iter().any(|&(g, _)| is_float(&votes[g]))
    {
        class.retain(|&(g, _)| is_float(&votes[g]));
    }
    let support = |g: usize| -> i32 {
        class
            .iter()
            .filter(|&&(d, _)| compatible(&votes[g], &votes[d]))
            .map(|&(_, n)| n)
            .sum()
    };
    let &(winner, _) = class
        .iter()
        .max_by_key(|&&(g, n)| (support(g), n, std::cmp::Reverse(g)))?;
    Some(apply_sign(votes, winner))
}

/// Is this vote a pointer? The pointer-first preference keys on it.
fn is_pointer(t: &Datatype) -> bool {
    t.get_metatype() == type_metatype::TYPE_PTR
}

/// Is this vote a float? The float-first preference keys on it.
fn is_float(t: &Datatype) -> bool {
    t.get_metatype() == type_metatype::TYPE_FLOAT
}

/// The signed/unsigned majority (original ballot `apply_sign`): an integer winner takes the
/// signedness that most same-width integer votes state. A tie, or a winner that is not an
/// integer, keeps the winner's own type.
fn apply_sign(votes: &[Rc<Datatype>], winner: usize) -> Rc<Datatype> {
    let won = &votes[winner];
    let size = won.get_size();
    let (mut signed, mut unsigned) = (0i32, 0i32);
    for t in votes.iter().filter(|t| t.get_size() == size) {
        match t.get_metatype() {
            type_metatype::TYPE_INT => signed += 1,
            type_metatype::TYPE_UINT => unsigned += 1,
            _ => {}
        }
    }
    let want = match won.get_metatype() {
        type_metatype::TYPE_INT | type_metatype::TYPE_UINT => {
            if unsigned > signed {
                type_metatype::TYPE_UINT
            } else if signed > unsigned {
                type_metatype::TYPE_INT
            } else {
                return Rc::clone(won);
            }
        }
        _ => return Rc::clone(won),
    };
    if won.get_metatype() == want {
        return Rc::clone(won);
    }
    votes
        .iter()
        .find(|t| t.get_size() == size && t.get_metatype() == want)
        .map_or_else(|| Rc::clone(won), Rc::clone)
}

/// Does a vote for `from` also support `to`? The same type does; two integral types of
/// one width do, since signedness has its own vote; nothing else does.
fn compatible(to: &Datatype, from: &Datatype) -> bool {
    if to.type_order(from).ok() == Some(0) {
        return true;
    }
    let integral = |t: &Datatype| {
        matches!(
            t.get_metatype(),
            type_metatype::TYPE_INT | type_metatype::TYPE_UINT | type_metatype::TYPE_BOOL
        )
    };
    integral(to) && integral(from) && to.get_size() == from.get_size()
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::weighted_pick;
    use crate::dtype::{Datatype, type_metatype};

    fn ty(size: i32, metatype: type_metatype) -> Rc<Datatype> {
        Rc::new(Datatype::new(size, metatype))
    }

    #[test]
    fn agreeing_votes_keep_the_folds_type() {
        let votes = [
            ty(4, type_metatype::TYPE_INT),
            ty(4, type_metatype::TYPE_INT),
        ];
        assert!(weighted_pick(&votes).is_none());
    }

    #[test]
    fn a_competing_pointer_vote_wins_over_integers() {
        let votes = [
            ty(4, type_metatype::TYPE_INT),
            ty(4, type_metatype::TYPE_INT),
            ty(4, type_metatype::TYPE_PTR),
        ];
        let won = weighted_pick(&votes).expect("votes disagree");
        assert_eq!(won.get_metatype(), type_metatype::TYPE_PTR);
    }

    #[test]
    fn a_float_vote_outranks_a_majority_of_integer_votes() {
        // `double a0` read by a float compare and by two bit ops that see the same eight bytes.
        let votes = [
            ty(8, type_metatype::TYPE_UINT),
            ty(8, type_metatype::TYPE_FLOAT),
            ty(8, type_metatype::TYPE_UINT),
            ty(8, type_metatype::TYPE_INT),
        ];
        let won = weighted_pick(&votes).expect("votes disagree");
        assert_eq!(won.get_metatype(), type_metatype::TYPE_FLOAT);
    }

    #[test]
    fn a_pointer_vote_still_outranks_a_float_vote() {
        let votes = [
            ty(8, type_metatype::TYPE_FLOAT),
            ty(8, type_metatype::TYPE_PTR),
            ty(8, type_metatype::TYPE_UINT),
        ];
        let won = weighted_pick(&votes).expect("votes disagree");
        assert_eq!(won.get_metatype(), type_metatype::TYPE_PTR);
    }

    #[test]
    fn signedness_follows_the_same_width_majority() {
        let votes = [
            ty(4, type_metatype::TYPE_UINT),
            ty(4, type_metatype::TYPE_INT),
            ty(4, type_metatype::TYPE_UINT),
        ];
        let won = weighted_pick(&votes).expect("votes disagree");
        assert_eq!(won.get_metatype(), type_metatype::TYPE_UINT);
    }

    #[test]
    fn a_signed_majority_keeps_an_int_winner() {
        let votes = [
            ty(4, type_metatype::TYPE_INT),
            ty(4, type_metatype::TYPE_UINT),
            ty(4, type_metatype::TYPE_INT),
        ];
        let won = weighted_pick(&votes).expect("votes disagree");
        assert_eq!(won.get_metatype(), type_metatype::TYPE_INT);
    }
}
