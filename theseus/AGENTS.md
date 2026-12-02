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
- T02: Rejected: the repro is a different bug from the one production shows. The production cases in this thread are functions returning float or double in XMM0, e.g. gcc -O0 `float stats(const float *xs, int n, float *var_out) { ...loop...; if (var_out) *var_out = ...; return mean; }`. On your branch build unlace still prints `void sub_14e8(long a0,int a1,float *a2)` with `if (!a2) return;` and no return value, exactly as on main. Your long double/ST0 change does not touch that path. Reproduce that shape (a float or double return through XMM0, an out-parameter store guarded by a null check, at gcc -O0 and -O2) and fix why the XMM0 return is dropped. Keep the ST0 change only if it stays correct on its own, and say so in the submission.
- T04: Close: the matcher change is right and the rawswitch tests pass (3 of 3; I ran them). One formatting fix, as with T05: rustfmt wants the last line of match_reg_copy split as `Some(if op == 0x89 {\n (start, r, m)\n } else {\n (start, m, r)\n })`. Leave the existing `(2..=MAX_ROWS).contains(&rows)` line as it is on main. Resubmit with only that change.
