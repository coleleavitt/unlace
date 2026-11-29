//! (unlace `godefer`) Where a Go function's deferred calls run: at each exit, most recently
//! registered first.
//!
//! Go runs the defers a frame has registered when it returns, last registered first
//! (`runtime.deferreturn` drains them). A `defer f(...)` the printer names at its
//! registration therefore repeats at every exit the registration reaches. This module
//! holds only that ordering: the caller feeds the registrations and exits of one function
//! in program order and gets the deferred names for each exit. It is not wired into the
//! printer yet, and it assumes the events form a straight line. A caller must pass only
//! the registrations that dominate the exit, because a registration on a sibling branch
//! does not run there.

/// One event on a path through a function, in program order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeferEvent<'a> {
    /// A `runtime.deferproc` registration of the named deferred call.
    Register(&'a str),
    /// A function exit (a `return`, or the end of the body).
    Exit,
}

/// The deferred calls that run at each `Exit` in `events`, in the order they run.
///
/// The result has one inner list per `Exit`, in the same order as the exits. Each inner
/// list holds the names registered before that exit and not yet run, most recent first.
/// Nothing runs at an exit with no earlier registration, which yields an empty list.
pub fn deferred_calls_at_exits<'a>(events: &[DeferEvent<'a>]) -> Vec<Vec<&'a str>> {
    let mut pending: Vec<&'a str> = Vec::new();
    let mut at_exits = Vec::new();
    for event in events {
        match *event {
            DeferEvent::Register(name) => pending.push(name),
            DeferEvent::Exit => at_exits.push(pending.iter().rev().copied().collect()),
        }
    }
    at_exits
}

#[cfg(test)]
mod tests {
    use super::{DeferEvent, deferred_calls_at_exits};

    #[test]
    fn one_defer_runs_at_each_of_two_returns() {
        let events = [
            DeferEvent::Register("unlock"),
            DeferEvent::Exit,
            DeferEvent::Exit,
        ];
        assert_eq!(
            deferred_calls_at_exits(&events),
            vec![vec!["unlock"], vec!["unlock"]]
        );
    }

    #[test]
    fn defers_run_last_registered_first() {
        let events = [
            DeferEvent::Register("close"),
            DeferEvent::Register("unlock"),
            DeferEvent::Exit,
        ];
        assert_eq!(
            deferred_calls_at_exits(&events),
            vec![vec!["unlock", "close"]]
        );
    }

    #[test]
    fn a_defer_registered_after_an_exit_does_not_run_there() {
        let events = [
            DeferEvent::Exit,
            DeferEvent::Register("unlock"),
            DeferEvent::Exit,
        ];
        assert_eq!(
            deferred_calls_at_exits(&events),
            vec![Vec::<&str>::new(), vec!["unlock"]]
        );
    }

    #[test]
    fn no_events_no_exits() {
        assert!(deferred_calls_at_exits(&[]).is_empty());
    }
}
