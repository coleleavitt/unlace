# theseus loop state for unlace (backup branch)

Not code. This branch holds the decompiler-judge loop's state, so a lost checkout does not lose it:

- `loop/`: `.theseus/threads.json`, `threads/*.md` and `state.json` (164 threads, rebuilt on 2026-12-03 after a
  reboot wiped /tmp, from the 2026-12-02 17:55 snapshot, the workers' Claude Code sessions and the engineer's
  transcript).
- `refexec/`: the scripts that put IDA's, Ghidra's, angr's, RetDec's and unlace's C through the tests, and the
  result rows (`fu`/`fi`: unlace and IDA on all 20,542 tested functions; `now`: unlace on today's main).
- `torture-measure/`: gcc torture and LLVM SingleSource measurements (`final-*`: today's main; `ida_*`: IDA 9.5).

Restore with `git worktree add ../state theseus/state` and copy `loop/*` into the checkout's `.theseus/`.
