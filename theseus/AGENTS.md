# Rules for parity workers

This file is the memory loop: every worker reads it at the start of every run.
An engineer's review rejection is added under "Notes from review" right away;
the rules curator later groups the notes into "Rules learned from review".

- The original source is the definition of correct; IDA and Ghidra are references, not oracles.
- Read unlace's AGENTS.md (repository root) before changing anything; its rules apply.
- Fix the class of input, not the repro. No code may test for values taken from your repro.
- Do not delete or weaken a test or an assertion to make it pass; the datatest corpus must stay at 675/675.
- Only crates/ and docs/spec/ are yours to change. A behavior change updates its docs/spec/ chapter in the same change (unlace's rule).

## Rules learned from review

## Notes from review
- T05: Close. The logic is right, the unit test covers the class, and the structsynth tests pass (68 of 68; I ran them, since run_tests only runs the datatests). One thing: rustfmt wants a space in `let add_term =|indexed` (make it `let add_term = |indexed`), per unlace's rule to format before committing. Also wrap the new docs/spec/05-types.md paragraph so no line runs past the others. Resubmit with only those two changes.
