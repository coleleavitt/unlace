# Pending golden update: four lift fixtures (issue #1297)

Status: proposal for owner review. tests/golden is hook-protected; nothing here changes a golden or the triage ledger.

## Problem
tests/golden/triage.toml marks four lift rows `exact-pass`. On main (run lane, `unlace-sleigh @@ test(/golden_lift/)`) their replay tests fail:

- ccmp.txt (AArch64)
- condexesub.txt (ARM8_le)
- lzcount.txt (ppc_32_be)
- gh9203-condexe-loopcopy.txt (riscv.lp64d)

## Bisect
- Passes at 61aaf45f72 and earlier; fails at 067514a57a (land merge #1575).
- Inside #1575, the per-arch spec syncs are the trigger: 46291b3f91 (AArch64), 611379d0ef (ARM), d86531bff3 (PowerPC), 78b91ec5ad (RISC-V).
- ff27f2f46d (slacomp wrapping-interval fix) passes on its own.

## Evidence it is renumbering
With `(unique,0x...,size)` offsets masked, all four fixtures match with zero differing lines and the same line counts:

| Fixture | Lines | Raw differing lines | Masked differing lines |
|---|---|---|---|
| ccmp.txt | 269 | 166 | 0 |
| condexesub.txt | 1471 | 410 | 0 |
| lzcount.txt | 14 | 6 | 0 |
| gh9203-condexe-loopcopy.txt | 80 | 23 | 0 |

Probe: branch probe/masked (e671ea5c8a), report-only test, not for merge.

## Proposed tests/golden/triage.toml change (owner to approve)
Reclassify the four rows from `exact-pass` to `stale-golden`:

```toml
[[golden]]
path = "tests/golden/vectors/lift/ccmp.txt"
class = "stale-golden"
consumer = "crates/unlace-sleigh/tests/golden_lift.rs"
reason = "AArch64 spec sync 46291b3f91 (#1575) renumbers unique varnode offsets; ops, operands and line count are unchanged (masked diff 0 lines)."
next_action = "Owner reviews the masked diff, then re-captures through the sanctioned golden path with a reviewed diff."

[[golden]]
path = "tests/golden/vectors/lift/condexesub.txt"
class = "stale-golden"
consumer = "crates/unlace-sleigh/tests/golden_lift.rs"
reason = "ARM spec sync 611379d0ef (#1575) renumbers unique varnode offsets; masked diff 0 lines."
next_action = "Owner reviews the masked diff, then re-captures through the sanctioned golden path with a reviewed diff."

[[golden]]
path = "tests/golden/vectors/lift/lzcount.txt"
class = "stale-golden"
consumer = "crates/unlace-sleigh/tests/golden_lift.rs"
reason = "PowerPC spec sync d86531bff3 (#1575) renumbers unique varnode offsets; masked diff 0 lines."
next_action = "Owner reviews the masked diff, then re-captures through the sanctioned golden path with a reviewed diff."

[[golden]]
path = "tests/golden/vectors/lift/gh9203-condexe-loopcopy.txt"
class = "stale-golden"
consumer = "crates/unlace-sleigh/tests/golden_lift.rs"
reason = "RISC-V spec sync 78b91ec5ad (#1575) renumbers unique varnode offsets; masked diff 0 lines."
next_action = "Owner reviews the masked diff, then re-captures through the sanctioned golden path with a reviewed diff."
```

## Not in this change
- The row-versus-match check (each replay test reading its row's class) is still open; it needs a test change, which is a separate PR.
- Whether the upstream oracle now emits the renumbered temporaries is not verified. If it does, the re-capture is safe; if it does not, the spec sync needs review.
- The stage-ledger half of #1297 is covered by the parity ledger (target/parity-ledger.toml), so no baseline file.
