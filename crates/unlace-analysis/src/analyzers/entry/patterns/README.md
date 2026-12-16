# Vendored Ghidra function-start byte-pattern XMLs

The `*.xml` here are vendored **verbatim** from upstream Ghidra
(`GHIDRA_REV` in `docs/history.md`, `cef869af04c4740a71ad31a55704045b1b0d1644`),
copied from `Ghidra/Processors/<P>/data/patterns/`. They are embedded via
`include_str!` in `mod.rs` (the analyzer tier has no spec-root file handle) and
parsed by the faithful port of `DittedBitSequence.initFromDittedStringData` +
`PatternPairSet.restoreXml`. They drive the **full byte-pattern function-start**
pass (`s1_entry::FuncStartPatternPass`, `--option funcstart_patterns on`,
default-off) — see `mod.rs`'s module doc.

| File | Upstream path | Loaded for |
|---|---|---|
| `x86-64gcc_patterns.xml` | `x86/data/patterns/` | x86-64 |
| `x86-64win_patterns.xml` | `x86/data/patterns/` | x86-64 |
| `x86gcc_patterns.xml` | `x86/data/patterns/` | i386 |
| `x86gcc_prepatterns.xml` | `x86/data/patterns/` | i386 |
| `x86win_patterns.xml` | `x86/data/patterns/` | i386 |
| `AARCH64_LE_patterns.xml` | `AARCH64/data/patterns/` | AArch64 (weak hits only: all `<possiblefuncstart/>`) |
| `ARM_LE_patterns.xml` / `ARM_BE_patterns.xml` | `ARM/data/patterns/` | ARM (by endianness) |
| `riscv_gc_patterns.xml` | `RISCV/data/patterns/` | RISC-V |
| `MIPS_LE_patterns.xml` / `MIPS_BE_patterns.xml` | `MIPS/data/patterns/` | MIPS |
| `PPC_LE_patterns.xml` / `PPC_BE_patterns.xml` | `PowerPC/data/patterns/` | PowerPC (weak hits only: all `<possiblefuncstart/>`) |

## Scope

The byte-decidable shapes are ported: a `<patternpairs>` whose post action is
an unconditional `<funcstart/>`, and a bare `<pattern>` with an unconditional
`<funcstart/>` (incl. the `*` mark-offset). A `<possiblefuncstart/>` pair is a
weak hit: a set made only of those (AArch64, PowerPC) reports them, and the entry
pass takes them on an ELF only, outside every `.eh_frame` FDE body; in a set with
strong starts they are dropped and do not hide a strong start inside their bytes.
The `after="defined"` / `validcode="N"` / `thunk` / `label` / `section` rules need a
`PseudoDisassembler`/`Listing` the analyzer tier does not have — a documented LOSS
(the same wall `s1_entry`'s module docs and `noreturn.rs` record). The upstream
`patternconstraints.xml` language→file dispatch is replaced by `for_arch`,
`for_object` (by format too: SysV x86 takes the gcc patterns alone) and
`for_language` (a SLEIGH language id, for a headerless image), selecting by
architecture and endianness; the PLT-thunk `*_prepatterns.xml`
(`FunctionStartPreFuncAnalyzer`, `thunk="true"`) and the jump-table
`ARM_switch_patterns.xml` are out of scope and not vendored.
