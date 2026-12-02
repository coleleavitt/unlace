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
- T03: Rejected: your repros are not the shape production still shows, and that is partly the harness's fault: this thread's stratum still says O0, but the key that reopened it (0e663f9bd0) comes from clang -O2. The failing cases are clang -O2 `parse_int`-style loops, `for (; *s; s++) { ...digit decode with early returns...; value = value * base + d; }`, where clang rotates the loop and tests `*s` at the bottom. On your branch build unlace still prints `while( true ) { ...; if ((int)a1 <= (int)v7) break; v5 = ...; v6 = *a0++; if (!v6) { ...; *a2 = v2; return 0; } } return 0xfffffffc;`, where IDA prints `do { ... } while (v6 != 0)` with the stores after the loop. Reproduce that with clang -O2 (an early `return -3` and a `break`-like `return -4` inside the body, the `*s` test at the bottom) and fix it. Drop the O0 broadening of `counted` (list walks, `while (s[i])`, read loops) from this change. It widens a default that no production case asks for. If you think it is right, say so in the submission, and it can be its own change.
