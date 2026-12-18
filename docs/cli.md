# The `unlace` CLI reference

The user-facing commands are the single Rust binary `unlace`
(`crates/unlace-cli`, built to `target/debug/unlace` by
`cargo build -p unlace-console -p unlace-harness -p unlace-slacomp -p unlace-cli`; add `--release` for `target/release/unlace` when timing). This is the full reference; the one-screen version is in
`CLAUDE.md`.

**Every subcommand describes itself.** `unlace <subcommand> -h|--help` prints that
command's own usage block — its flags, what they take, and the shape of its `--json`
document — and exits `0` before anything is loaded, so it needs neither an input binary
nor a compiled `.sla`. `unlace --help` lists the subcommands. Help goes to stderr, as
every usage block in this CLI does.

All command output goes through a fallible stdout boundary. A downstream reader that closes
the pipe early is a normal terminal condition, not the `println!` panic (exit `101`) it used
to be: no panic text, no broken-pipe diagnostic. It suppresses the *diagnostic*, not the
*verdict* — the command still exits with the code its own work earned, so `unlace catalog --check | head`
on a stale catalog exits `1`, with or without a reader. Other stdout write failures are real errors: reported, and exit `1`.

Thin Mach-O loads and CLI metadata probes use a private read-only file mapping.
Keep the input file unchanged for the duration of analysis: private mapping does
not isolate reads from external writes or truncation. Set `UNLACE_LOAD_MMAP=off`
to use the owned input path instead; mapping failures also fall back to that path.
Fat Mach-O and other formats retain their existing reads. In-process byte overlays
modify owned regions without writing to the input file.

An ELF whose **section table is unusable** is loaded anyway, from its program headers.
A corrupt `e_shoff`/`e_shnum`/`e_shstrndx` used to reject the whole file — every
command exited `1` with `not in recognized object file format: Invalid ELF section
header offset/size/alignment` on an image `readelf -l` reads happily. The section
table is link-time metadata; the entry point and the `PT_LOAD` map are not, so it is
dropped and the run continues, printing one line on stderr naming what was dropped
and what survived:

```
$ unlace functions ./sstripped --json
[unlace] ELF section table unusable (57007 section headers at e_shoff 0xdead run
2176129 bytes past the end of a 161156-byte file); continuing from the program
headers (entry 0x80492d0, 2 load segment(s))
```

Discovery then works from the executable `PT_LOAD` segments, so `functions`,
`decomp_all`, `disassemble` and `strings` all answer (`strings` reports
`"scanned": "segments"`). A UPX-packed image is left alone: it is section-less too,
but its load segments are a decompressor stub, and the zero-discovery diagnostic
pointing at `unlace unpack` is the more useful answer.

A PE whose **data-directory count does not fit its own optional header** is loaded
anyway, from the directories that are really there. `NumberOfRvaAndSizes` is
declared separately from the room `SizeOfOptionalHeader` leaves for the array;
Windows reads whichever is smaller, and packers overwrite the field, so a count of
1531532893 in a header holding 16 directories used to exit `1` with `not in
recognized object file format: Invalid PE number of RVA and sizes` before any code
was mapped. The count is clamped to what fits — the real import table, not a
fabricated one — and the run continues, printing one line on stderr:

```
$ unlace functions ./packed.exe --json
[unlace] PE NumberOfRvaAndSizes is 1531532893, but only 16 data directories fit in a
224-byte optional header; clamped to 16 (entry 0x40908e, 8 section(s))
```

A PE whose **DOS header `e_magic` is not `MZ`** is loaded anyway when `e_lfanew`
(offset `0x3c`) still points at a `PE\0\0` signature. The format used to be sniffed
from the first two bytes alone, so an image whose first byte was overwritten exited
`1` on every command with `not in recognized object file format: Unknown file magic`
(or `unrecognized input format` from `unlace decompile`) although its NT headers and
section table were intact. `MZ` is restored in the loaded copy only (the file is
never modified), and the run continues, printing one line on stderr:

```
$ unlace functions ./UnholyDragon-150.exe --summary --json
[unlace] PE DOS header e_magic is 0x5a15, not MZ (0x5a4d); loaded via e_lfanew 0xe8
-> PE signature (repaired in memory; the file is unchanged)
```

Each of these header repairs is also listed, verbatim and without the `[unlace] `
prefix, in the `warnings` array of `unlace functions --summary --json` (and as
`warning<TAB>…` lines in its text form), so a caller that reads only stdout still
learns that the image it is orienting in was repaired. A well-formed image has
`"warnings": []`.

## Compiling and verifying SLEIGH specs

`unlace specs` forwards compilation arguments to `slacomp`. `unlace specs --diff`
only prints verification guidance; it does not invoke a compiler or run checks.
From the source checkout's root:

```sh
cargo test --release -p unlace-slacomp --test compiler_parity
cargo test -p unlace-harness --test parity datatests
```

The first command compares decompressed `.sla` contents with pinned Ghidra
outputs. The second checks decompiler behavior against the datatest baseline.
These are separate contracts: passing the datatests does not establish compiler
output equality. Fixture provenance is in
`crates/unlace-slacomp/tests/golden/README.md`; the retired live C++
differential is described in `docs/history.md`.

## Where unlace finds the engine and the specs

`unlace` runs two programs besides itself — the decompiler console `decomp_dbg`
(behind `decompile`) and the SLEIGH compiler `slacomp` (behind `unlace specs`) —
and both are built into it: `unlace decomp_dbg` and `unlace slacomp` are those
programs, and `unlace` launches itself that way. `catalog` reads the option table
in-process and needs neither the console nor specs, unless `--decomp-dbg` or
`UNLACE_DECOMP_DBG` selects a separate console. The engine also needs a SLEIGH tree, found in
this order when nothing pins it:

- **built in**: a release `unlace` (cargo feature `embed-specs`) carries the tree and
  unpacks it once, under a name derived from its contents, into the per-user cache
  directory — `%LOCALAPPDATA%\unlace`, `~/Library/Caches/unlace`, or
  `$XDG_CACHE_HOME/unlace` (default `~/.cache/unlace`) — falling back to the system
  temp directory;
- **a repo checkout**: the repo's `specs/`, above `target/<profile>/`, or the `specs/` of the
  checkout the binary was built from when its target dir lives elsewhere (`CARGO_TARGET_DIR`);
- **beside the binary**: a `specs/` directory inside or next to the one holding
  `unlace`, then one in the current directory.

A probe that finds nothing names the directories it looked in, and why a built-in
tree could not be unpacked.

A tree of SLEIGH sources is enough: the engine compiles each language's `.slaspec` into the
`.sla` cache the first time a binary needs it and reuses the image after (`UNLACE_SLA_CACHE`
below). A `.sla` that sits beside its `.slaspec` as a regular file at least as new as its
sources, or with no `.slaspec` at all (a release tree), is used as is.

Each `UNLACE_*` variable is also read under its old `UNLACE_*` name (a deprecated alias;
`UNLACE_*` wins when both are set).

| Variable | What it pins |
|---|---|
| `UNLACE_SPECS` | The SLEIGH tree passed as `-sleighpath` (`SLEIGHHOME` is the engine's own name for the same thing). Wins over a built-in tree. |
| `UNLACE_DECOMP_DBG` | A separate `decomp_dbg` binary to run instead of the built-in console; a non-empty value also makes `catalog` query that build. `--decomp-dbg PATH` does the same for one `decompile` or `catalog` run, and wins over the variable. |
| `UNLACE_SLA_CACHE` | Where compiled `.sla` images are cached (default `$XDG_CACHE_HOME/unlace/sla`, else `~/.cache/unlace/sla`). Content-addressed by the sources and the compiler; safe to delete. |
| `UNLACE_SLA_LAZY` | `0` decodes the whole `.sla` when it loads, instead of its subtables (constructors, p-code templates, decision trees) on their first use. For A/B timing; the output is the same either way. |
| `UNLACE_SLACOMP` | A separate `slacomp` binary for `unlace specs` to run instead of the built-in compiler. |
| `UNLACE_ROOT` | The repo root, when the binaries are not in-tree: `specs/` is read from it. |
| `UNLACE_DECODE_JOBS` | Decode lanes for the discovery walk, without `--jobs` — what `--jobs N` exports for the duration of the load (capped at 32, forced to `1` in pool workers). |
| `UNLACE_DECODE_MIN_BYTES` | Lowers the 8 MiB executable-bytes floor under which the lanes decline. The only way to get lanes on a small image; the equivalence tests set `0`. |
| `UNLACE_DECODE_INTERVALS` | Intervals per lane (default 32, clamped to 4096). A measurement knob. |
| `UNLACE_DECODE_SELFCHECK` | `1` runs both walks, compares them field by field and returns the serial result; `abort` panics on a difference. Keeps the runtime's panic report, as `UNLACE_DECODE_STATS` does. |
| `UNLACE_DECODE_STATS` | `1` prints one line of lane/interval/round/crossing/decode counts and the walk, merge and lane-memory figures. It also keeps the runtime's panic report for a lane fault, which the fallback otherwise silences. |
| `UNLACE_DECODE_FAULT` | Test-only: `<n>` panics lane `n` once, `spawn:<n>` makes lane `n`'s spawn fail — the two fallback paths. |
| `UNLACE_CGROUP_ROOT` | Test-only: the directory read in place of `/sys/fs/cgroup` by the `--max-fn-memory` cgroup default and when `--jobs auto` reads a cgroup's headroom. |
| `UNLACE_JOBS_FAULT` | Test-only, comma-separated: `panic:<addr>` / `panic-once:<addr>` / `stall:<addr>` make a `--jobs` worker panic (the first time only) or wedge as it starts the target at that byte address (`*` for every target), `stall-again:<addr>` wedges it only the second time that target starts in a run, `spawn:<n>` refuses every worker spawn after the first `n`, and `load-abort:<n>` makes the first `n` worker loads of the run abort as a refused allocation does (`*` for every one) — the pool's re-run paths. A stall only ends when `--max-fn-seconds` is non-zero. |

An override wins over all of these, and one pointing at nothing is reported as
such rather than silently re-probed.

### Load-time option variables

The options a load reads before any `option` command can run also have
variables. Each entry point (`unlace`, the console, the datatest harness) reads
them once per load into the program's load options (`LoadOptions`,
`crates/unlace-middle/src/p0_knowledge/loadoptions.rs`). The program keeps those
values for its analysis commit and its decompiles. `--option NAME VALUE` and the
console's `option NAME VALUE` set the same option for one run. The variables are
input only: unlace does not write them to carry an option. The CLI keeps
`--image` and the image-selection `--option` values in its own invocation
settings, and hands them to a child process through that child's environment.

A global `--noret-rules FILE` (or `--noret-rules=FILE`) gives the no-return pass a user rename-rule file, tried before the shipped `data/NoReturnRenames` (spec chapter 01, "Rename rules"). It names the same file as `UNLACE_NORET_RULES` below and wins over it. Without either, only the shipped rules apply.

| Variable | Option |
|---|---|
| `UNLACE_GOABI`, `UNLACE_CIL`, `UNLACE_DELPHIABI`, `UNLACE_PPCAPU`, `UNLACE_PPC32PICIMPORTS`, `UNLACE_MACHO_ARM64E` | `goabi`, `cil`, `delphiabi`, `ppcapu`, `ppc32picimports`, `macho-arm64e` (language and loader selection) |
| `UNLACE_KERNELCACHE`, `UNLACE_KERNELCACHE_BOOT`, `UNLACE_DYLD_IMAGE`, `UNLACE_DYLDCROSSREFS`, `UNLACE_MACHO_SLICE` | `kernelcache`, `kernelcache-boot`, `dyldimage` (`--image`), `dyldcrossrefs`, `--slice` (which image of a file is read) |
| `UNLACE_IFUNCFPRET`, `UNLACE_EXPORTTRIE`, `UNLACE_DEBUGLINK`, `UNLACE_SYMBOLNAMECHARS`, `UNLACE_NAMELADDER` | `ifuncfpret`, `exporttrie`, `debuglink`, `symbolnamechars`, `nameladder` (symbol names) |
| `UNLACE_SOURCELANG`, `UNLACE_LIBCTYPES`, `UNLACE_CALLTARGETTYPE`, `UNLACE_DWARFSCOPES`, `UNLACE_DWARFENUMTYPEDEF`, `UNLACE_RUSTSTDSIGS` | `sourcelang`, `libctypes`, `calltargettype`, `dwarfscopes`, `dwarfenumtypedef`, `ruststdsigs` (types and signatures) |
| `UNLACE_OBJCIVARS`, `UNLACE_OBJCSDK`, `UNLACE_SWIFTTYPES`, `UNLACE_CODESTRINGS` | `objcivars`, `objcsdk`, `swifttypes`, `codestrings` |
| `UNLACE_LOAD_OBJC`, `UNLACE_LOAD_STRINGS`, `UNLACE_LOAD_MMAP` | `off` skips the Objective-C or string pass at load, or copies a thin Mach-O instead of mapping it |
| `unlace_pdb_path`, `unlace_pdb_symsrv`, `unlace_fid_db`, `UNLACE_FLIRT_SIGS` | the `.pdb` file and symbol store, the `.fid` database, the FLIRT `.sig` files |
| `UNLACE_NORET_RULES` | the no-return rename rule file (`name ptn rpl` lines, `ptn` a regex), tried before the shipped rules; the per-run `--option noretrules FILE` names the same file (`off` clears it); `--noret-rules` names the same file, see the spec chapter 01 "Rename rules" |
| `UNLACE_ARM_ISA` | the ARM/Thumb decode mode of a 32-bit ARM load that names none; read once into `LoadOptions::arm_isa` at each environment-mode load, and an unrecognized value fails each load that reads it |

Trace, debug and fault-injection variables (`UNLACE_*_TRACE`, `UNLACE_*_DEBUG`,
`UNLACE_DUMP`, `UNLACE_ACTION_PROF`, `UNLACE_TIMING` and the test-only ones above) are read where
they act and are never option state.

**Environment boundary.** Option variables are read at three places: the entry
points (the `unlace` binary's startup and subcommand setup, the `decomp_dbg`
console's start); the console's `load file` and `load raw` commands, which read
their options once when the load begins; and inside a gate, only as the fallback
when no load is in force on the thread. Option values do not travel through the process environment between loads: a program keeps the `LoadOptions` it was loaded with. In a console session an `option` changes the held program and the options its next `load file` starts from; no other load reads it. The program does not write these variables to carry an option: the CLI sets them only on a child process it starts (`decomp_dbg`, `slacomp`), through that child's environment, and no code on a load path calls `std::env::set_var`. Test code sets and restores them around a test (see `notes/load-options-plan.md`, "Remaining environment use").

A separate engine binary can come from a different build than `unlace`: an
override pointing at another install. (The built-in console is `unlace` itself, so it always
matches.) `unlace` passes its build identity to every `decomp_dbg` it runs (as
`UNLACE_PARENT_BUILD`). A child from another build
answers, and `unlace` prints one warning on stderr naming both, then carries on:

```
$ UNLACE_DECOMP_DBG=/opt/unlace-v1.329/decomp_dbg unlace decompile ./a.out main
warning: decomp_dbg is a different build from this unlace
  unlace:     0.1.0 (source 6cbd2f1a5e1f83af) /home/me/unlace/target/release/unlace
  decomp_dbg: 1.329 (source 91c04e7d2b3a5f60) /opt/unlace-v1.329/decomp_dbg, chosen by UNLACE_DECOMP_DBG
```

An identity is the version `unlace --version` prints plus a fingerprint of the
child's production source graph, the workspace manifest and `Cargo.lock`.
`decomp_dbg` uses the `unlace-console` engine graph. Two source builds of different trees therefore differ even
though both report the workspace version, while a checkout's debug and release
builds agree. Matching builds print nothing. The warning never goes to stdout,
so a `--json` document stays clean. A child older than the handshake cannot
answer: it runs as before, without a warning.

## The parity gates

The datatest and stage corpora run as `cargo test -p unlace-harness --test parity`; the
commands, filters, `UNLACE_BLESS=1` and the baseline rules are in
[`docs/dev-setup.md` § Gates](dev-setup.md#gates).

## `unlace decompile` — one function

```bash
unlace decompile ./a.out main
unlace decompile ./stripped.bin 0x401040 --addr
unlace decompile ./a.out main --option compareform canonical
unlace decompile ./sparc.elf main --option returnpair single
unlace decompile ./a.out main --language rust
```

Drives `decomp_dbg` as a subprocess and captures `print C` via `openfile write`, so
interactive prompts never pollute the output. `--option NAME VALUE` (repeatable) and
`--kassert "<args>"` flip phase-model sub-phase assertions per run; `--mode
auto|reliable|aggressive|fast` applies an option preset (`docs/modes.md`).
For an AArch64 target (any compiler spec with `<prefersplit>`), a single-function
decompile also bootstraps its direct callees' recovered parameter types — at most
32, no recursion, types only — so a split-register argument takes the callee's
type; `--option protoorder off` disables it. Batch and `--jobs` keep their own documented schedules.
`--max-fn-memory MiB` stops the decompile once `decomp_dbg` holds more than MiB
resident and the function has added 64 MiB (see *Per-function memory limit*
under `decomp_all`, including its cgroup default) and reports `per-function
memory limit exceeded` instead of being killed. The limit covers the flow
follow too, which recovers the function's jump tables before the decompile
starts. `--max-fn-seconds N` is the
wall-clock half (default 120, the same as `--json`; `0` disables): `decomp_dbg`
arms it as the drive's cooperative deadline (see *Per-function watchdog* under
`decomp_all`), and separately for the flow follow of its `load function`
step, and a function still running at N seconds in either fails with
`per-function decompile budget exceeded (N s) in <pass>`, a note naming the
flag, and exit 1 instead of spinning on.

`--json` emits the `decomp_all` document for the one selected function (see
*The JSON documents* under `decomp_all`), and takes the same record
selection: `--no-vars` and `--omit aliases,line_mappings,variables,types` behave as they
do there. Without `--json` both are refused, since the C text carries none of
those collections. `--tokens` and `--storage` add the token source map and each
variable's storage to that record, as they do there, and are refused without
`--json` too; `unlace map` (below) answers span and address questions from the two.

`--cfg-dot` replaces the C on stdout with the function's basic-block graph as Graphviz DOT
(`digraph`, one node per basic block labelled with its index and address range, one edge
per CFG out-edge), so `unlace decompile BIN FUNC --cfg-dot | dot -Tsvg` renders it. The same
dump is the `cfg dot` console command. It is refused with `--json`.

`cfg sblocks` (console only) prints the structuring hierarchy the same way: one node per
structure node, labelled with its kind (`If`, `WhileDo`, `Ls`, ...) and, for a basic block, its
code range; one edge per component. The hierarchy exists once the function is structured, so run
`print C` first; before that it is a single root node.

`--trace` adds, on stderr after the C, the `phase status` dump for the decompiled
function: the pipeline variant, and the maturity its last pass reached with the facts
settled there (`maturity: complete (settled: ssa, high-variables, flow, ...)`, see
`docs/spec/00-overview.md` §0.10). Stdout is unchanged; `--trace` is refused with
`--json`, whose record keys stay as they are.

An option **name** is checked before anything is loaded, on every surface that takes
`--option`, and an unrecognized one exits 2 rather than running as if it had not been
given. Names are case- and separator-sensitive, so the message names the nearest
catalogued spelling when there is one:

```bash
unlace decompile ./a.out main --option LOWEREDSWITCH off
#   error: option LOWEREDSWITCH: Unknown option (did you mean "loweredswitch"?);
#          `unlace catalog` lists every settable name
```

The **value** is the engine's to judge — each option owns its own grammar — so it is
answered at the point of application rather than in the parser, and a refused one
exits 1 on every surface with the reason the engine gave:

```bash
unlace decompile ./a.out main --option realtypes zzz
#   error: option realtypes: Must specify toggle value, on/off
```

`unlace catalog` lists each option's accepted values.

`--rules FILE` (repeatable) adds the p-code rewrite rules of a TOML rule file to the
simplification pools for this run; see *`--rules FILE`* below for the file and its checks.

**A generated name is a selector.** unlace calls a function no symbol covers
`sub_<addr>`, and it prints such a name for entries the whole-binary inventory
does not hold — a recovered tail call renders `sub_1170(a0)`, and `unlace strings`
names a literal's owner from the reference walk's own flow attribution. Those
names now select:

```bash
# `unlace strings` reported sub_100a3be as the owner of "No error information";
# before, only the address form reached it
unlace decompile ./graphy sub_100a3be
#   char * sub_100a3be(unsigned int a0) { ... }
```

The name is read as the address it spells only when some naming style would
*mint* it there, and only when that address holds mapped bytes — so it lands on
exactly what `--addr` on the same address lands on, and a real symbol spelled
that way still wins. All three styles count, not just the run's own, because
`--option namestyle` decides how a generated name is *printed* and `unlace
functions` reports the default spelling whatever the run asks for:

```bash
unlace functions ./a.out --json          # ... "name": "sub_15dc" ...
unlace decompile ./a.out sub_15dc --option namestyle ghidra
#   unsigned long sub_15dc(void) { ... }   # same function as func_0x000015dc
```

Anything else keeps the by-name miss:

```bash
unlace decompile ./graphy sub_deadbeef
#   error: no function "sub_deadbeef" in ./graphy; for a stripped binary pass
#          an address with --addr
```

**The C spelling works on Mach-O.** Mach-O decorates a C identifier with a
leading underscore, so `int main(void)` is stored as `_main` and the name a
caller reads in the source is not one the image carries. unlace tries the name as
given first and, only on a miss, retries it decorated — so an image that really
does carry both spellings still answers the one that was asked for, and no other
container gains an underscore it never had.

```bash
unlace decompile ./mre main            # the image spells it _main
#   unsigned int main(void) { ... }
```

**A miss says what the image does carry.** The by-address advice is for a
stripped image, and it is given only when the image really is one — every entry
named by an engine placeholder. Otherwise the miss names the near spelling, or
says how many names the image has:

```bash
unlace decompile ./mre decode
#   error: no function "decode" in ./mre; did you mean "_decode" (0x100000378)?
unlace decompile ./mre zork
#   error: no function "zork" in ./mre; this image names 6 functions, none
#          spelled that way
```

`unlace functions` lists them. A near spelling is the same identifier under a
different ABI decoration, never a merely similar name. A name that labels a
global instead (a data symbol, a PE or Mach-O data export) is answered as data,
not lifted as code:

```bash
unlace decompile ./mre audit_global
#   error: no function "audit_global" in ./mre; it names data at 0x100004000
#          in __data, not code -- `unlace read` shows its bytes
```

**An import name selects the code half.** A dynamically linked image spells an
import's name twice — on the forwarding veneer a direct `call` targets, and on
the IAT/GOT slot that veneer reads — so `strcmp` matches two entries. The
executable one wins: the veneer is the only candidate that has a body, so the
selector is answered there rather than refused.

```bash
unlace decompile ./mach-o-crackme strcmp
#   int strcmp(char *a0,char *a1) { ... }      # the __TEXT,__stubs veneer
```

Both entries stay in `unlace functions` — a slot with no veneer (`__DATA,__got`,
`__DATA,__nl_symbol_ptr`, an IAT entry a `call [slot]` reaches directly) is the
only place its name appears at all — and every surface that takes a name
(`decompile`, `decomp_all --functions`, `disassemble`, `read`, `xrefs`)
resolves it to the same veneer. The narrowing needs **exactly one** executable
candidate, so two same-named definitions in different code sections of a
relocatable object still report the ambiguity with every candidate listed.

When an import has no body-bearing veneer, `decompile` and explicitly filtered
whole-binary decompilation refuse its IAT slot with exit code 1. The diagnostic
names the import and slot and explains that the bytes are a loader-written
pointer, so neither an executable section flag nor direct `--addr` turns
adjacent IAT words into instructions. Among several `--addr`/`--functions`
selectors of one filtered run, a selector naming such a slot is reported as
`warning: <diagnostic>; skipped` and the others still decompile; the run fails
only when the skips leave nothing to decompile. Inventory, graph, disassembly/read, and
xref consumers still resolve the slot because they do not lift a body. An
explicit `--define-function` or `--assert function` declaration overrides the
loader classification when the image's import directory is known to be false.

**The instruction budget.** Flow following decodes at most `maxinstruction`
instructions per function — 100000 by default, which no ordinary function comes
near and an obfuscated one blows through. Past the budget the decompiling
surfaces **truncate** the flow and emit the body they did decode, under a
warning header that says so:

```bash
# a 1.8M-instruction MBA-obfuscated checker: a truncated body, not a failure
unlace decomp_all ./crackme.exe --functions sub_140001000 --json
#   "code": "unsigned int sub_140001000(...)  // warn: Exceeded the 100000
#            instruction budget: some flow is truncated ..."

# ask for more of it (the cost is roughly linear, in time and in memory)
unlace decomp_all ./crackme.exe --functions sub_140001000 --option maxinstruction 400000 --json

# or make the overrun fatal again, which is upstream's policy and the engine default
unlace decompile ./crackme.exe main --option errortoomanyinstructions on
#   error: Flow exceeded maximum allowable instructions
```

Both options are upstream `OptionDatabase` names rather than phase-model ones, so
they are reachable through `--option` on every surface but do not appear in `unlace
catalog`. `--max-fn-seconds` (see `decomp_all` below) is the wall-clock half of
the same budget, and `--max-fn-memory` the memory half.

The jump-table ceiling is the other budget a giant function hits: a switch whose
range check admits more than `jumptablemax` cases (1024 by default) is not
recovered, and its dispatch prints as a computed call (`// jump-as-call`).
`jumptablemax` is catalogued (`unlace catalog`), and the same value bounds how far
`unlace functions`/`xrefs`/`strings`/`crypto`/`blobs` follow a switch table:

```bash
unlace decompile ./state_machine.exe 0x14000c0b0 --addr \
    --option maxinstruction 4000000 --option jumptablemax 100000
```

`unlace functions --summary --json` (and `functions --reachable-from --json`) report
which functions would hit either budget before anything is decompiled; see `limits`
below.

**An address inside another function is decompiled as asked, and said to be
one.** `--addr` declares that a function starts where it points — that is how an
entry discovery missed is reached at all — so it is never refused or moved. But
an address inside a function discovery *did* find decompiles to a plausible
`sub_<addr>` that is only a fragment of its neighbour, so stderr names the
function whose inventory extent (the `size` `unlace functions --json` reports)
holds it, and the offset:

```bash
unlace decompile ./unlace_repro.exe 0x140001040 --addr
#   int sub_140001040(int a0) { return a0 * 0xb + -4; }
#   note: 0x140001040 is interior to sub_140001030 (0x140001030+0x10), not an entry
#         unlace discovered; decompiled from 0x140001040 as asked (--define-function
#         0x140001040 declares a function there)
```

Select the containing function by its name or entry address to decompile it
whole; if a function really starts there, `--define-function <addr>` makes it an
entry and the note goes away. The exit status is unchanged. It is the address
the selection resolves to that is checked, so the fragment's own name (`unlace
decompile ./unlace_repro.exe sub_140001040`), a Thumb address carrying its mode bit
and an object's `.text+0xOFF` answer the same way, and so does `decomp_all` for each target selected by `--addr` or `--functions` — one
note per record. With `--json` the record of such a
target carries it as `interior_to`: `{name,address,address_hex,offset}`. No other
record has the key, so every other document is byte-for-byte what it was.
On a DOS program, where a function's extent ends with its flow (see `size` under
`unlace functions`), an address after that end and short of the next function is
in no function: it has no `interior_to`, and stderr says whose flow ended before
it (`note: 0x3a880 is past the end of sub_3a856 at 0x3a872, after the last
instruction its flow reaches, and in no function unlace discovered; ...`).

**`--define-function <start[-end][=name] | @file>`** (repeatable) tells unlace where a
function starts and ends. Every boundary unlace knows is otherwise *derived* —
discovery finds the entries, and the extent is the address-contiguous clip to the
next one over an unbounded flow follow — which is the wrong answer on exactly the
images where reverse engineering is hard. A missed entry merges two functions into
one; a phantom one invents a function that is not there.

```bash
# an entry discovery missed: name it and decompile it
unlace decompile ./packed.bin 0x4014a0 --addr --define-function 0x4014a0=stage2

# two functions merged into one: say where the first really ends
unlace decompile ./packed.bin --addr 0x4013c9 --define-function 0x4013c9-0x401420=stage1

# keep the boundaries you worked out, and pass them to every later command
cat > bounds.txt <<'EOF'
# recovered by hand from the unpacked image
0x4013c9-0x401420 = stage1
0x401420-0x401500 = stage2
EOF
unlace functions ./packed.bin --json --define-function @bounds.txt
```

`start` declares the entry: it gets a function symbol (so call sites name it), it
enumerates in `unlace functions`, and it resolves by name. `end` is **exclusive** and
declares the extent: flow following stops there, so the body no longer swallows its
neighbours, and the extent reported by `unlace functions --json` is the declared one
rather than the clip. `=name` is optional and names the entry (an entry the image
already named keeps its name unless you supply one); `end` is optional too — a bare
`--define-function 0x4014a0` asserts an entry and leaves the extent natural.
Addresses are hexadecimal with or without `0x`.

A name that one of unlace's built-in libc signature tables knows also carries that
signature to the entry, so declaring the callee gives its call sites a prototype
and not just a spelling — `--define-function 0x8048968=ptrace` on a stripped,
statically linked image turns `ptrace()` into
`ptrace(v18[-0xc],v18[-0xb],(void *)v18[-10],(void *)v18[-9])`. The load-time
prototype passes cannot reach this case: they match a name the *image* carries,
and a stripped image carries none. An explicit `--assert prototype` on the same
function still wins.

A name that a call-fixup targets installs that fixup the same way:
`--define-function 0x6519c0=__ftol2_sse` makes each `fld …; call 0x6519c0` a plain
`(int)(…)` conversion of its x87 operand. On a PE32 i386 image unlace already
recognizes the MSVC `__ftol` family by its bytes, so this is only needed for a
helper build it does not know.

A declared `end` that cuts real control flow is reported rather than silently
truncating the body: the function carries a `// warn: Function flows out of bounds`
comment on its prototype and one at each cut edge, naming the address the edge left
for. That holds for a conditional branch over the end as much as for fall-through
past it — including a branch to the exclusive end itself, which is what a
tail-clipped `if (err) goto fail;` looks like. A correct boundary ends in a return
or a recognized tail transfer and produces no warning. With `tailcalljump on`
or `direct`, a terminal conditional branch to a separately known function entry
outside the declared extent is a tail call on its taken path. Unknown targets
and mid-function addresses still clip and warn, so that comment is the signal
to review the range.

A declaration also survives the whole-binary filter. Unfiltered `decomp_all`
and the browser inventory decompile only entries inside a
section flagged executable, which is a guess a packer defeats simply by not
setting the bit — a NEOLite-packed PE flags all six of its sections
`INITIALIZED_DATA|READ|WRITE`, `.text` included. There `unlace functions` listed the
declared entry and `unlace decompile` emitted its body while `unlace decomp_all`
with the same flag answered `count: 0`. A declared entry is now kept whatever the
section flags say; nothing undeclared is lifted with it. And a run that finds
nothing in an image which declares where execution starts is reported as the
failure it is, rather than as an empty success:

```console
$ unlace decomp_all ./packed.exe --json
error: no functions discovered in ./packed.exe: its entry point 0x4f7001 lies in
section .NEOpack, which the image does not flag executable -- pass
`--define-function 0x4f7001` to decompile there anyway
```

The `@file` form is the durable one: one declaration per line, `#` comments and
blank lines skipped. unlace does not write boundaries back into the image, so the file
is the artifact — generate it, diff it, and pass it to every invocation. The flag is
accepted by `decompile`, `decomp_all`, `functions`,
`decompile-graph`, `disassemble`, `read` and `raw-pcode`; a declaration is applied
after analysis has had its say, so it overrides discovery rather than competing with
it. The console spelling, for a hand-driven `decomp_dbg` session, is
`function bounds <start> [<end>] [as <name>]`.

A declaration outside the bytes the input maps is kept, and said to be. An
assertion can name what the image does not hold — a routine in a boot ROM or another
module that the code calls at a fixed address — and the declared name is what those
calls then render as. What it cannot supply is bytes. So each declaration is checked
against the image's mapped bytes (the extent, or just the entry when no `end` is
given), and one that is not wholly mapped gets one `warning:` on stderr from every
command above. A segment the image declares inaccessible, such as a Mach-O
`__PAGEZERO`, counts as unmapped here even though `read` lists it as zero fill. The `--json` documents of `functions`, `decompile`, `decomp_all`,
`disassemble`, `read` and `raw-pcode` also carry the sentence in a top-level
`notes` array (`decompile-graph` says it on stderr only), and
the entry's record in `functions` and `decomp_all` carries a `declared` object:

```console
$ unlace functions ./ls --json --define-function 0x999999999-0x9999999a1=asserted_unmapped
warning: declared function asserted_unmapped at 0x999999999-0x9999999a1: its entry
0x999999999 is not mapped in this input; the function is kept as asserted (calls to it
use its name), but there are no bytes there to decompile or disassemble
#   "notes": ["declared function asserted_unmapped at 0x999999999-0x9999999a1: ..."],
#   {"name": "asserted_unmapped", "address_hex": "0x999999999", ..., "size": 8,
#    "declared": {"bytes": "unmapped"}}
```

`declared.bytes` is `mapped` when the whole extent is in the image, `partial` when
the entry is but the extent runs past the mapped bytes (the warning names the first
unmapped byte), and `unmapped` when the entry itself is not mapped. Every declared
entry carries it, so a row without `declared` is one unlace found rather than one it
was told about. Exit statuses and the C are unchanged: `functions` still lists the
entry and exits 0, and a command that needs the bytes of an `unmapped` entry
(`decompile`, `disassemble`) still refuses it, now after the warning that says why.
A section flagged non-executable is not a reason to warn; a declaration there is
honored as described above.

**`--assert <directive> | @file`** (repeatable) is the other half: where
`--define-function` tells unlace where a function *is*, `--assert` tells it what
anything *is*. Everything unlace knows it derived, and until this flag the only
levers the `unlace` binary offered were `--option` and `--kassert` — the console has
carried `rename`, `retype`, `map param`, `map return`, `map address`,
`comment instruction` and `parse line extern` all along, unreachable.

```bash
unlace decompile ./a.out authenticate --json \
  --assert 'prototype authenticate int authenticate(char *user,char *pass)' \
  --assert 'type v2 char[16]' \
  --assert 'name v2 credbuf'
```

```text
- unsigned long authenticate(char *a0,char *a1)     - char v2 [8];
+ int authenticate(char *user,char *pass)           + char credbuf [16];
```

One directive per `--assert`, keyed by intent rather than by phase:

| directive | what it states |
|---|---|
| `prototype <func> <C declaration>` | the signature of `<func>` — a name or an entry address (parameter names and calling convention included) |
| `param [<func>::]<i> <storage> <C typedecl>` | the storage and type of one input |
| `return [<func>::]<storage> <C typedecl>` | the storage and type of the return value |
| `name [<func>::]<symbol> <newname>` | rename a local. For `name`, `type` and `isolate`, `<symbol>` may also be `<addr>@<storage>`: the local with an instance in that storage written by the instruction at `<addr>` (the key `split` takes; in-process surfaces, not the console script). A key one byte into its instruction (Hex-Rays' spelling), a write simplification removed, and a stack key inside a structure still find the local (spec chapter 06, §6.6) |
| `type [<func>::]<symbol> <C type>` | retype a local |
| `format [<func>::]<addr> hex\|dec\|oct\|bin\|char [<value>]` | the form the constant read by the instruction at `<addr>` is printed in |
| `isolate [<func>::]<symbol>` | this local is its own variable: it is not merged with another |
| `typedef <C declaration>` | intern a `struct`/`union`/`enum`/`typedef` so `type` can name it |
| `data <addr> <C typedeclaration>` | a named, typed global at an address |
| `stack <func>::<offset> <C typedeclaration>` | a named, typed local of `<func>` at this offset from the stack pointer at its entry (`stack main::-0x178 char *saved_ptr`; the offset is hex with `0x`, else decimal). Each decompile of the function seeds it as a name- and type-locked stack symbol, as a DWARF local is. When the slot was promoted into registers, the variable holding its value takes the name; a slot no variable (or several) holds is rejected with the reason. Not stored in a project file yet |
| `comment [<func>::]<addr> <text>` | a comment rendered into the C at that instruction |
| `flow [<func>::]<addr> branch\|call\|callreturn\|return` | the flow out of this instruction is not what unlace decided |
| `callee [<func>::]<callsite> <name\|address>` | the indirect call at this instruction goes to this function |
| `callproto [<func>::]<callsite> <C declaration>` | the arguments and return of the one call made by the instruction at `<callsite>` |
| `function <start>[-<end>][=<name>]` | the `--define-function` spelling, on this plane |
| `readonly <addr>+<size>` | the bytes in this range never change at run time |
| `volatile <addr>+<size>` | device memory: every access is a real access |
| `bytes <addr> <hex\|@FILE>` | the bytes mapped here are these, whatever the file holds |
| `register <name> <hex value> [<addr>+<size>]` | the register holds this value on entry to code in the range (everywhere without one), a tracked register as a processor spec's `tracked_set` states it: `register CS 0xf000 0xf0000+0x10000` |
| `split [<func>::]<addr> <storage>` | the variable at this instruction and storage is kept out of merges (the console runs it as `split local`, before the first decompile; the in-process surfaces seed it into the decompile). Applied by the merge's isolated-variable test |
| `map [<func>::]<symbol> <symbol>` | the first printed local is forced onto the second, after the first decompile (the console runs it as `map local`). The merge keeps its intersection check, so two live variables stay apart |
| `noprop [<func>::]<addr>` | the definition at this instruction is not copied forward by propagation: `RulePropagateCopy` declines its COPY. Blind-landed; the measured effect is in the PR |
| `noreturn <func>` | the function (a name or a `0x` entry address) never returns: each caller stops at its calls to it; a function is declared at an entry nothing starts at. Every surface applies it; the console script spells it `function noreturn <func>` |

Storage is a register name (`RDI`), the console's `%RDI`, or its address grammar
(`[stack,-0x18,8]`). Addresses are hexadecimal with or without `0x`. A size is
decimal unless it carries a `0x`, and `<addr> <size>` is accepted wherever
`<addr>+<size>` is. A C type may be anything the console's `parse line` accepts,
including a `typedef` you asserted earlier in the same run.

A `data` declaration replaces inferred strings that overlap its byte range,
including one that runs past either end. Interior named data and previous
explicit declarations retain their mappings.

**`name`/`type` reach the register locals, not just the stack ones.** A local
unlace prints with a storage comment — `unsigned long v6; // rax` — has no symbol
behind it; naming one used to answer `No symbol named: v6` no matter how it was
spelled. It now resolves. A `name` alone changes nothing but the name: the second pass
finds the variable by its instances and names all of it, so a merged register
local is never split, re-merged with a neighbour or retyped by being renamed.
A `type` that keeps the variable's width and kind (an integer to an integer, a
float to a float, a pointer to a pointer) types the whole variable the same
way: only its declaration, the casts at its uses and, for an enumeration,
`bool` or a character type, the constants it is assigned or compared with
change. A pointer to a structure, union, array or function also reaches type
inference, on every part of the variable, so its fields print; the variable
keeps its name and number, but its type can reach its copies and the signature
and reshape their expressions. A `type` that changes the
width maps a locked symbol over the variable's storage at its use point, and
can split or merge the variable. A new name that is a C keyword or a type's
name (`name v6 int`, `name v6 uint4`) is `rejected`. A `name` or `type` whose
local the output does not then declare under that name, or with that type, is
reported refused (`fatal`), with the reason, never `applied`: the C came back
without it. A local the printer had to suffix, because the name already belongs
to another identifier (`name v7 score` prints `score_1` when the program has a
function `score`), is `applied`, with a detail saying what it was printed as,
and later directives reach it by that name (`name score_1 total`). A `type`
that gives a stack local a scalar of another width is `rejected` before it
applies (`Storage is 32 bytes, the stated type is 8`); a structure, union or
array may grow or narrow it, within the stack. Two independently retyped whole-frame locals may not cover the same stack bytes: that would emit separate C objects and lose their alias. Declare one aggregate or union covering the shared storage instead. A whole scalar local keeps its explicitly stated type even when a merged storage instance retains a weaker recovered type. If coalescing drops the direct Symbol binding, a matching type-locked member must still confirm the carried declaration type.

```bash
unlace decompile ./graphy sub_1005350 --json --assert 'type v6 unsigned long *'
#   unsigned long *v6;  // rax        (was: unsigned long v6;)
```

A bare `type <local> <T>` states no name, so the retyped local keeps its `vN`
while the retype leaves the variable whole; `type v6 unsigned long *vmtop` pins
a name outright.
Register assertions identify a definition at its native address and width.
Saved copies, joins and later reuse of that register remain distinct. JOIN
values, temporaries and ambiguous definition addresses use a validated
dataflow anchor. A missing or ambiguous anchor rejects the directive rather
than applying it to another value.

**`format` and `isolate` change how one constant or one local is shown.**
`format <addr> oct` prints the constant the instruction at `<addr>` reads in
octal; the forms are `hex`, `dec`, `oct`, `bin` and `char`. The address is the
one `unlace disassemble` shows for the instruction, and `--json` lists the
addresses behind each line of C in `line_mappings`. When the instruction reads
several constants, a `<value>` (decimal, or hex with `0x`) picks one, and the
rejection of a request without it lists them. An address where the decompiled
function reads no integer constant is `rejected`, and so is a constant that
prints as an enum's name and a `char` request for a value wider than 32 bits,
which no character literal holds. A format that was taken and
whose constant the second pass does not find again is reported refused
(`fatal`).

```bash
unlace decompile ./mode.so is_rwx --assert 'format 0x1304 oct' --assert 'format 0x130c oct'
#   return (a0 & 0777) == 0755;       (was: return (a0 & 0x1ff) == 0x1ed;)
```

`isolate <symbol>` keeps a local out of the merges unlace chooses to make: a
copy with its source, and the result of an operation with its input, which
is what prints one variable for two values (`v1 = v1 * 3 + 1;`) or reuses a
parameter (`a0 *= 3;`). The isolated local keeps the values it is defined
with, and the other value gets a declaration of its own. Values that meet
where two paths join are one variable and stay one. The name is resolved as
`name` resolves it, so a register local, a stack local and a parameter can
all be isolated.

```bash
unlace decompile ./a.out triple --assert 'isolate a0'
#   v2 = a0 * 3;                      (was: a0 *= 3;)
```

With `option stackviews on`, the console command `print stack objects` lists
logical frame objects at declared address uses: calls, typed pointer assignments,
volatile writes, and declared pointer returns. Each record includes its
physical range, native use addresses and the reaching definitions of its bytes.
Repeated unchanged contents share a record; overwrites can create another at
the same address. `uncertain` records retain incoming bytes or opaque effects.
These records do not allocate separate storage or stop escaped pointers aliasing.
The record's `object_<address>_<slot>` identifier accepts ordinary `name` and
`type` directives. Equal layouts reused at one address can therefore receive
independent names and types:

```text
name obj_reuse::object_40104b_1 initial
name obj_reuse::object_401064_1 replacement
type obj_reuse::initial struct SemanticPair
```

`decompile --json` and `decomp_all --json` expose these selectors in a
per-function `stack_objects` array when objects were recovered. Each row has
`id`, `name`, `stack_offset`, `size`, `defined`, and `uses`; each use has its native
`address`, input `slot`, and declared pointee `type`. `name` initially equals
`id`, then reflects an applied object name. Pass `id` to a function-scoped
`name`/`type` directive. Native addresses follow the CLI's address units; treat
selectors as opaque identifiers. `--no-vars` suppresses these records.

For an existing mapped frame layout, a logical name can appear as a typed
`<name>_view` pointer into that physical object. Repeated uses of the same family
share one pointer; different families can name the same address independently.
The declared frame object keeps its layout. Name collisions add a numeric suffix.

The asserted type must be complete and occupy the same number of bytes. Named
objects appear as members of the shared backing, such as `frame.initial.left`
and `read_pair(&frame.replacement)`. Each native use must still match its byte
family after replay. Packed or ambiguous writes can retain raw storage views.

**Every `name`/`type` in one run reads the output you were shown.** Each
directive's identifier is looked up in the C unlace printed before any of them
applied, so directives on different locals work in any order, and `name v1 v2`
with `name v2 v1` swaps the two. A later directive may also use a name an
earlier one gave (`name v1 rc` then `type rc unsigned int`). When an identifier
is both a printed name and a name an earlier directive gave a different local
(`name v1 v2`, then `type v2 ...` or `name v2 x`), the directive is `rejected`
as an ambiguous name, naming both locals. The exception is a `name` whose new
name was also printed (`name v2 v1` after `name v1 v2`, or a rotation): it
renames the local printed under the identifier. Two register locals that share a
register at different widths (`char *s; // rax` and `uint4 v1; // eax`) can both
be named when their definition identities are distinct.

**A directive renumbers no other local.** Every local keeps the `vN` the output
you were shown printed, so after `name v9 idx` the old `v10` is still `v10` and
the next directive naming it still reaches it. The renamed local's number is
left unused. A local that loses its number to a rename (`name v3 v7` when `v7`
exists) and a local the directives created (a retype that splits a variable)
take a number past the last one printed, so a number never comes back on a
different variable; a variable a retype merged away leaves its number unused.

Parameter `name` and `type` directives update the signature and its body uses.
They retain the parameter's native storage, so a retype must occupy the same
number of bytes. Renames also survive reuse of the incoming stack area and
repeated console decompiles.

**Write the type in C.** The standard scalar keywords — `void`, `char`, `short`,
`int`, `long`, `float`, `double`, `signed`, `unsigned`, `_Bool`, `wchar_t` — are
accepted in any legal combination, in return position, in parameter position and
as a `type`/`param`/`return`/`data` operand, so a declaration unlace emitted can be
pasted straight back at it:

```bash
unlace decompile ./a.out sub_140004dcc --json \
  --assert 'prototype VirtualAlloc void *VirtualAlloc(void *p,unsigned int n,unsigned int a,unsigned int b)'
```

An `enum` takes the layout gcc and clang give it: `int`-wide (signed if a
constant is negative) unless a constant needs `long long`, with its unvalued
constants counting on from the one before. gcc for `arm-none-eabi` defaults to
`-fshort-enums`, which makes enums as narrow as their constants; state that
layout, or any packed enum, with C23's underlying type, `typedef enum Mode :
unsigned char { IDLE, RUN };`.

**A parameter may be named after a type.** unlace interns a type called `code`,
and a `-g` binary interns every DWARF type name it uses, so the name you want
for a parameter is often already a type name; the declaration still reads it as
the parameter's name, exactly as C does:

```bash
unlace decompile ./graphy 0x1005350 --addr --json \
  --assert 'prototype 0x1005350 unsigned long vm(unsigned char *code,unsigned int index,void *ctx)'
```

Only the parenthesised form stays a type: `int4 (code)` is a function of one
`code`, which is what C reads it as.

A tag you declared earlier in the same run is usable as a type, in the `struct
X` / `union X` / `enum X` spelling as well as by bare name — including as a
return type, which is how a function returning a small struct by value gets its
field accesses back:

```bash
unlace decompile ./qjs main \
  --assert 'typedef struct JSValue { unsigned long payload; long tag; };' \
  --assert 'prototype sub_875e0 struct JSValue JS_ReadObject(void *ctx,char *buf,unsigned long len,unsigned int flags)'
```

A record may name its own tag, a sibling record defined by a later `typedef`, or
a tag declared ahead of its body (`typedef struct Node;`), as C allows, and the
decompiled code reads through those pointers as fields (`n->next->next->val`),
including from a prototype stated before the body:

```bash
unlace decompile ./a.out walk \
  --assert 'typedef struct Node;' \
  --assert 'prototype walk int walk(struct Node *n)' \
  --assert 'typedef struct Node { struct Node *next; int val; void (*visit)(struct Node *n); };'
```

A record cannot hold itself, or a tag that has no body yet, by value. A record
that already has a body, or a name the type library already holds (`struct
stat`, `socklen_t` from an IDA database's local types), may be stated again with
the same layout, which changes nothing; a different layout is rejected with the
first difference (`Cannot redefine a completed record: struct
_SECURITY_ATTRIBUTES: member 2 (bInheritHandle) type: int8 here, int4 in the
existing type`). Member names are not compared, and the existing ones stay.

**`<func>` is what the prototype binds to, not the name inside the
declaration.** The reason to state a signature at all is usually that the
function has no name worth keeping, so the declaration gets written under the
name the function deserves:

```bash
unlace decompile ./rage.exe sub_1400055e0 \
  --assert 'prototype sub_1400055e0 void *sha256(void *out,void *input)'
```

```text
- void sub_1400055e0(unsigned int *a0,unsigned long long *a1)
+ void * sub_1400055e0(void *out,void *input)
```

The declaration supplies the types and the parameter names; `sha256` names
nothing — a prototype does not rename the function (`name` renames a local).
The `function` directive does: add `--assert 'function 0x1400055e0=sha256'` and
the function is `sha256` everywhere, its old name kept as an alias (`unlace
decompile` prints the new name when you select the function by it; the
in-process surfaces — `decomp_all`, the browser — print
it however you selected it).
The console spelling is `map prototype <func> <C declaration>`, which is why
`<func>` survives into a hand-driven `decomp_dbg` session too; `parse line
extern <decl>` binds by the declared name and can only confirm a signature for
a function that is already called that.

**`<func>` may be an entry address instead of a name**, in `prototype` and in a
`param`/`return` qualifier alike. A name is tried first, so nothing changes for
a function you can name; an address is what you need when you cannot, and it is
the only way to say which of two same-named functions you mean — a PE import
thunk and the IAT slot it jumps to are both called `sqrt`, and every call in the
program goes to the thunk:

```bash
unlace decompile ./KeyCheker.exe sub_140001890 \
  --assert 'prototype 0x140003ddf float8 sqrt(float8 x)'
```

```text
- v26 = (double)sqrt();
+ v26 = sqrt(v35._0_8_);
```

A `0x`-prefixed operand that starts no function is **rejected**, naming the
address, rather than accepted and dropped. The address you selected with `--addr`
always counts as one: pointing `--addr` at an address declares that a function
starts there, so a directive may name the very address this run is decompiling
even when discovery never found an entry at it.

```bash
unlace decompile ./illusion.exe 0x401571 --assert-strict \
  --assert 'prototype 0x401571 void decrypt(unsigned int key, unsigned int start, unsigned int end)'
```

```text
- void sub_401571(unsigned int a0,int4 a1,int4 a2)
+ void sub_401571(uint4 key,uint4 start,uint4 end)
```

**A prototype may name its calling convention**, in either of the two C
positions — before the return type, or between the return type's `*` and the
function name, which is where Windows headers put it:

```bash
unlace decompile ./Cube.exe sub_401ba0 \
  --assert 'prototype 0x4050a6 void * __stdcall LoadLibraryExW(unsigned short *n,void *f,unsigned int g)'
```

The conventions you may name are the ones the target's compiler spec declares —
`__stdcall`, `__cdecl`, `__fastcall` and `__thiscall` on x86 Windows,
`__stdcall`, `MSABI` and `syscall` on x86-64 gcc. The convention decides where
each argument lives, so declaring one on a callee changes what the caller's
arguments resolve to. On 32-bit x86 a spelling the spec does not declare is
**rejected** rather than ignored, so a misremembered convention name cannot
silently leave the default in place. Elsewhere IDA's convention names (below)
name the target's one convention and are read as the default.

**IDA's declaration dialect is read**, in `prototype`, `callproto` and `typedef`
alike (`crates/unlace-console/src/idaproto.rs`), so a signature copied out of
IDA, a Hex-Rays listing or an IDA type library works as it is:

- the convention IDA prints on every function (`__fastcall` on any x86-64
  target, `__cdecl`) where the spec does not declare it, as the default;
- `__usercall`/`__userpurge` locations as `@` storage, in the syntax IDA
  prints them (`__spoils<...>` is dropped):
  - one register, named in IDA's case or the target's (`@<eax>` is EAX,
    `@<x1>` is AArch64's `x1`): `int __usercall f@<eax>(int a@<ecx>)` places
    `a` in ECX and the return in EAX;
  - a register pair, most significant first, as one value joined from both:
    `unsigned __int64 __usercall f@<edx:eax>(unsigned __int64 x@<edx:eax>)`;
  - a stack offset, counted from the stack pointer at the call (above the
    return address an x86 call pushes), with an optional width: `int b@<^4>`
    is `[stack,0x8,4]` on 32-bit x86, `@<^8.4>` four bytes at `^8`;
  - bytes inside a register, `reg^off.width`: `char c@<ecx^1.1>` is CH;
  - a scattered value, each piece at its byte offset in the value, joined
    when the pieces tile it: `__int64 x@<0:ecx, 4:^0.4>` is the low half in
    ECX and the high half in the first stack argument.

  A location whose width is not the type's, a piece the target has no
  register for, a scattered value with a gap or overlap, a register-relative
  location (`@<[esi+8]>`, memory a register points at) and a fixed address
  have no storage a parameter can take and are **rejected** with that reason;
- `X *__shifted(T, delta) p`, IDA's shifted pointer to the `X` that sits
  `delta` bytes into a `T`, as a relative pointer: its accesses print through
  its parent (`ADJ(p)->b` for `int *__shifted(S,8) p` reading `p[-1]` in
  `struct S {int a; int b; int c;}`). The type is named
  `<X>_shifted_<T>_<delta>` (`int_shifted_S_0x8`, `m0x4` for `-4`), and
  `T` must be a type the declaration or an earlier `typedef` defines;
- `__int8` to `__int64`, `_BYTE`/`_WORD`/`_DWORD`/`_QWORD`, `_BOOL1` to
  `_BOOL8` and `_UNKNOWN` as their C types; `__int128`, `_OWORD` and the
  `__m64`/`__m128*`/`__m256*`/`__m512*` vector types as types of their width;
- `__noreturn` as a `noreturn` directive on the same function, and the marks
  `__hidden`, `__return_ptr`, `__struct_ptr`, `__ptr32`, `__ptr64`,
  `__unaligned`, `__cppobj`, `__attribute__((...))` and `__declspec(...)`
  dropped;
- `()` as `(void)`, a C++ reference as a pointer, a trailing `const`
  dropped, and a qualified or decorated C++ name (`std::vector<int>::push_back`,
  `Foo::~Foo`, `operator new`) or an Objective-C method name
  (`-[NSString length]`) folded into one identifier
  (`std__vector_int___push_back`); a template type the type library defines
  (`std::__1::vector<wchar_t>::const_iterator`) is found under that spelling. A
  folded class, or a method's class, nothing defines that the declaration only
  points to (`std__string *this`, `NSString *self`) becomes a record of unknown
  members; any other unknown type name stays an error;
- on a Mach-O, the Objective-C runtime names `id`, `SEL`, `Class`, `IMP`,
  `BOOL` (`bool` on arm64, `signed char` on x86-64), `instancetype`,
  `NSInteger`, `NSUInteger` and `CGFloat` as IDA's macOS libraries define them,
  when no type library did;
- IDA's enum base written as one word (`enum E : unsigned__int8 {...}`), and
  a negative enumerator of a signed base written as its unsigned bits
  (`enum E : __int32 {A = 0xFFFFEB88}`), read as C; an unnamed bit-field
  (`unsigned __int16 : 2;`) named `pad<n>`; an array of unstated length a
  pointer in a parameter (`const char *argv[]`) and dropped as a record's
  flexible last member; an empty record body (`struct tag {}`) a record of
  unknown members; and a `__attribute__((packed))` record laid out packed
  (each member right after the one before, aligned to one byte; one with a
  bit-field is refused);
- a type name of the image's C library (`size_t`, `pid_t`, `HWND`) from the
  type library its imports are typed from (`--option typelib`, which reads
  IDA's own `.til` files from `UNLACE_TIL_DIR`), and the glibc and kernel
  integer names IDA's Linux libraries use (`__pid_t`, `__off_t`, `u64`,
  `umode_t`); a `struct`/`union` tag on a name the library holds as another
  kind (`union pthread_attr_t`) is dropped. Only words in a type's position are
  looked up, so a member or parameter named like a library type (`Version`)
  stays a name;
- a record defined inside another (`union {DWORD Flags; struct {...};}`, IDA's
  anonymous bit-field structs) is defined first as its own record, named by its
  tag or `<parent>__<n>`, and an anonymous member, including one written as its
  type alone (`struct Outer::$::$A;`, `$A;`), is named `anon<n>`;
  `enum __dec`/`__hex`/`__bitmask` display formats are dropped, and IDA's
  anonymous type names (`$8CE80F6F...`) become identifiers.

```bash
unlace decompile ./fauxware authenticate \
  --assert 'prototype authenticate int __usercall authenticate@<eax>(char *user@<rsi>, char *pass@<rdi>)'
```

```text
- if (!strcmp(pass,sneaky))
+ if (!strcmp(user,sneaky))
```

On IDA 9.5's own type libraries, 348 of 348 sampled Linux x86-64 prototypes,
and 200 of 200 Windows x64 ones with `UNLACE_TIL_DIR` set, parse this way; of
18,919 Hex-Rays function headers, 99% do. Of sampled Windows SDK type
definitions, every typedef and enum, 59 of 60 structs, 54 of 60 unions and 55
of 60 function types do. Reading a `.til`, a forward declaration (`struct
sqlite3;`) becomes a record of unknown members and a `wchar_t` typedef keeps
its type, so a prototype pointing to either parses.

Widths come from the target's own compiler spec, so `long` is eight bytes on LP64
and four on LLP64. Ghidra's sized spellings (`int4`, `uint8`, `float8`,
`undefined`) still work and take precedence for a name the type factory already
knows. A combination that is not a C type (`short long`, `float int`) is rejected
by name.

**The two range directives are for memory unlace cannot classify by itself**, which
on a hostile or embedded image is most of it. `--option readonly on|off` is a
program-wide switch, not a range, and the loader's own read-only markup stops at
what the section flags say:

```bash
# `.data` is writable, so the loader never calls it read-only -- but nothing in
# this program writes these eight bytes, and the agent has checked.
unlace decompile ./fw.elf sample --assert 'readonly 0x404028+8'
#   - return scale * a0 + bias;
#   + return a0 * 7 + 100;

# 0x50000000 is a device register. Two reads of it are two reads; without this
# they are two loads of one unwritten address and CSE merges them.
unlace decompile ./fw.elf sample --assert 'volatile 0x50000000+4'
#   - return dat_50000000 * 2;
#   + v1 = dat_50000000; return v1 + dat_50000000;
```

Asserting a `readonly` range turns read-only propagation on for the run, because
painting a range read-only and then not folding it would be a directive that is
accepted and does nothing. It is applied *before* your own `--option`s, so an
explicit `--option readonly off` still wins.

**`bytes` is for code that does not exist in the file.** A packer's plaintext
appears only once the packer has run, so nothing a loader can read will ever
contain it; without this directive the recovered layer had to be written back
into a *copy* of the executable with an external script, and every later run
started from that copy instead of from the original plus a statement.

```bash
# `decrypt_stage1` rewrites the 2967 bytes above itself. Hand the recovered
# plaintext back at the addresses it belongs to and the next layer decompiles.
unlace decompile ./crackme.exe 0x43d0c6 --addr --assert 'bytes 0x43d0c6 @notes/stage1.bin'
#   - void sub_43d0c6(void) { return; }        // the ciphertext decodes to nothing
#   + *(int *)(v2 + 0x403393) = v2 + 0x40294c; // the stage-2 body
```

The payload is one unbroken run of hex digits (an optional `0x` is allowed), or
`@FILE` for raw bytes — which is what makes a whole recovered layer a single
directive. The overlay lives in the load image, so **the file on disk is never
touched**, and `--assert @overrides.unlace` beside a `function <start>-<end>=<name>`
line for each recovered function is the durable form: state the bytes and the
boundaries once, replay them on every run.

The statement must land before anything reads those addresses, so it is applied
ahead of the analysis commit. Two consequences worth knowing: an address no
loaded segment maps is *rejected*, naming the span, rather than invented; and
function discovery has already run on the file image, so functions inside a
recovered layer are yours to declare (`function`/`--define-function`) rather than
unlace's to find.

**`flow` is the structuring lever**, and the one directive that changes which
bytes are even *in* the function. unlace decides at P2 whether an instruction
branches, calls, calls-and-does-not-return, or returns; on an obfuscated or
hand-written image it gets that wrong, and everything downstream inherits the
mistake. Stating the right answer costs one line:

```bash
# `sub_13c9` reaches an indirect `call *%rdx` that never comes back, so flow
# walks on into its twenty-four neighbours and the body is 25 dead temporaries.
unlace decompile ./a.out --addr 0x13c9 --json --assert 'flow 0x1405 return'
#   - v2 = (**(void **)(...))(dat_4014); v3 = sub_1129(v1); ... return v2 + v3 + ...;
#   + return dat_4014;
```

The four words are the console's own (`Override::stringToType`): `branch` reads
the instruction as a jump — which is what puts an indirect call back through
switch-table recovery — `call` as a call, `callreturn` as a call whose
fall-through is dead (the "does not return" case), and `return` as the end of the
function. A type the engine cannot apply at that instruction (`call` on an
indirect call has no destination to make direct) is neither silently dropped nor
fatal to the function: the override is rejected, the body you would have got
without the directive still comes back, and the run exits non-zero with the
engine's own reason.

```console
$ unlace decompile ./a.out --addr 0x13c9 --assert 'flow 0x1405 call'; echo "exit $?"
int sub_13c9(void)
...
error: --assert "flow 0x1405 call" refused by the pipeline: Could not apply flowoverride (the C below does not show it)
exit 1
```

**`callee` states where an indirect call goes.** unlace prints a call through a
table or a function pointer as the pointer expression, because the destination
is not in the code. When you know it, name the call instruction and the
function, by name or by entry address:

```console
$ unlace decompile ./ops.so twice
  v1 = (*(int (*)(unsigned long,unsigned int))**(unsigned long **)&table[(a1 & 3) * 8UL])(a0,a2);
$ unlace decompile ./ops.so twice --assert 'callee 0x147a handle_open'
  v1 = handle_open(a0,a2);
```

The call is rebuilt as a direct call before the function is analysed, so the
callee's name and prototype apply to its arguments and its result. An indirect
jump (`jmp *%rax`) is taken as a tail call: a call to the function, then a
return (no return after a callee that never returns); no switch is recovered
from it. The statement outranks a destination unlace would recover itself, such
as the import a `call *slot(%rip)` loads. The directive is rejected when the
instruction is a direct call, when it is not a call or an indirect jump, and
when the destination is not a function (declare one first with `function`). A
second `callee` for the same call site replaces the first, which is reported
rejected. A call site the function's flow never reaches is refused after the
decompile, and the run exits non-zero. In the console the same fact is
`override indirect <callsite> <name|address>`, given after `load function`.

**A `call` override follows the RET-call chain it starts.** `push
<continuation>; push <target>; ret` is a call written without a `call`
instruction: the `ret` pops `<target>` and jumps to it, and the callee returns to
`<continuation>`, which is the instruction right after the `ret`. Packers and
crackmes build whole bodies out of them, one link per callee. Reclassifying one
link recovers one call — and the next link is still a `ret`, so the rest of the
body is dead and prints as `return;`, with nothing to say the chain continues.
So `call` and `callreturn` walk the chain from the link you named and plant
themselves on the rest of it. The walk follows unconditional jumps, falls through
everything else, and stops at the first `ret` the run reaching it did not push a
continuation for — an ordinary epilogue, which never pushes the address of the
instruction after itself, so an ordinary `flow <addr> call` extends to nothing.
The console prints the links it added.

```console
$ unlace decompile ./bm3.exe 0x401757 --addr --assert 'flow 0x40176f call'
-  void sub_401757(void) { LoadLibraryA(s_40151e); }
+  dat_40151a = GetProcAddress(LoadLibraryA());
+  ...  VirtualProtect(...); CreateFileA(...); ReadFile(...);   /* 21 more links */
```

**Every directive's fate is reported.** `--json` grows an `assertions` array — one
row per directive, in the order you gave them, carrying the directive text, its
phase and sub-phase, `applied` or `rejected`, and a reason:

```json
{"directive": "name v9 credbuf", "kind": "name", "phase": "P9",
 "subphase": "naming-policy", "status": "rejected",
 "detail": "No symbol named: v9", "fatal": false}
```

A rejection is also printed on stderr, on both surfaces. It is **not** fatal by
default — a batch of forty renames against a re-decompiled binary must not lose the
other thirty-nine to one stale name — and `--assert-strict` makes any rejection
exit non-zero.

`"fatal": true` is the exception, and it exits non-zero on its own. It marks a
directive unlace accepted and then **refused while applying it**. A rename that never
bound leaves a correct body one annotation short and you can see which. A refused
`flow` override leaves C that describes a different control-flow graph than the one
you asked for and looks exactly like the C you wanted. A `name` or `type` that bound
but whose local the replayed C does not then declare under that name or with that
type leaves C that may already be reshaped by it, under the names you meant to
replace. Both are reported as the run's verdict.

**Order matters, and so does scoping.** Directives are applied in the order given:
`type v2 char[16]` then `name v2 credbuf` retypes and then renames, where the
reverse leaves the second naming a symbol the first renamed away. `name` and
`type` name a *local*, which does not exist until the function has been decompiled
once, so unlace decompiles it twice — but only when such a directive is present, so
nothing else pays for it. A directive that names no function binds to the function
being decompiled; on a run that decompiles more than one (`decomp_all`) it is rejected rather than applied to every function that
happens to have a `v2`, so qualify it:

```bash
unlace decomp_all ./a.out --json --assert 'name authenticate::v2 credbuf'
```

**A qualifier names the function the directive describes, which need not be the
one being decompiled.** `param` and `return` describe a *signature*, and a
signature is exactly the thing a caller needs to know about its callee, so
qualifying one with a callee's name states that callee's prototype and the call
site renders against it:

```bash
unlace decompile ./maze.exe sub_402020 \
  --assert 'param sub_401c50::0 ECX char *maze' \
  --assert 'param sub_401c50::1 EDX char *moves'
```

```text
- v15 = sub_401c50();
+ v13 = sub_401c50((char *)maze,moves);
```

The declared storage is the storage the argument is read from, which is what
makes a non-default convention statable at all: `ECX`/`EDX` above is a
`__fastcall` callee, and the same two directives spelled against stack storage
render different arguments. Slots may be declared in any order and one you do
not name is `undefined`; declaring them all is the same statement as a
`prototype` directive with the storage added.

**`callproto` states one call.** `prototype` describes a function and `data` can
type a function-pointer global, but a call through a pointer or a register has
no callee symbol to carry a signature, and a variadic callback takes different
arguments at each call. `callproto` gives the call made by one instruction its
own declaration, in the grammar `prototype` takes:

```console
$ unlace decompile ./vlog.so report --assert 'data 0x2458 void (**logger_slot)(char *fmt, ...)'
  (**v1)("%s %d %d",a1,(unsigned long)a0,(unsigned long)(a0 + 1),*v1); // jump-as-call
$ unlace decompile ./vlog.so report --assert 'data 0x2458 void (**logger_slot)(char *fmt, ...)' \
      --assert 'callproto 0x13b0 void f(char *fmt, char *s, int a, int b)'
  (**v1)("%s %d %d",a1,a0,a0 + 1); // jump-as-call
```

The call is laid out under the default calling convention, so a declaration
naming any other (`__thiscall` on x86) is **rejected**; a name the compiler
spec gives the default one (`__cdecl` on x86-64 Windows) is accepted. A
parameter followed by `@<storage>` is read from that storage instead of the
place the convention gives it (`int a @R8D`, `char *s @[stack,0x8,8]`, or an
IDA location such as `long long x @<edx:eax>`; a register name is found in any
case, and one the target lacks is rejected), and a
`@<storage>` after the parameter list places the return value; the parameters
without one are placed by the convention around those that have one. An address where the function
makes no call is **rejected** with `No call is made at this address`, and of
two directives for one call the later is applied and the earlier **rejected**.

`comment`, `flow`, `callproto`, `name` and `type` describe the inside of one
function body and have no cross-function reading, so qualifying one with a
function this run did not decompile is **rejected** — with a `warning:` line naming it, and a
non-zero exit under `--assert-strict` — rather than quietly applied to the
function that was selected.

A range property is painted before the image's symbols are mapped, because
mapping a symbol folds the property into it and never consults the range again —
so a range you state is honoured even where the loader already gave the address a
name. There is deliberately **no** `global` directive: `global add` is the console
command that would carry it, and every stock cspec's `<global>` already claims the
whole default data space (`<range space="ram"/>`), so on any ordinary image the
range is global before you say anything. `global add`/`global remove` are wired
and usable from `decomp_dbg` (the removal direction is the one that moves the C),
but a directive that is accepted and inert has no place on this plane.

The `@file` form is the durable one, exactly as for `--define-function`: one
directive per line, `#` comments and blank lines skipped, and the file is the
artifact — unlace does not write assertions back into the image.

```bash
cat > overrides.unlace <<'EOF'
# worked out from the strings and the xrefs
prototype sub_401200 int check_license(char *key,int len)
name sub_401200::v3 keylen
type sub_401200::v2 char[32]
data 0x601048 char *expected_key
flow sub_401200::0x40123f return   # the dispatch tail never comes back
readonly 0x601050+16   # the key table, written only by the installer
volatile 0x40021000+4  # RCC->CR
EOF
unlace decompile ./a.out sub_401200 --json --assert @overrides.unlace
```

Accepted by `decompile`, `decomp_all` and `functions`.
The console spellings, for a hand-driven `decomp_dbg` session, are the commands in
the table's second column.

**`--types <file.h | dir>`** (repeatable) loads C declarations from a header for
this run, so a program built against a library unlace has no table for shows that
library's types instead of bare integers. Each function declaration becomes the
prototype of the function or import of that name, and each `struct`, `union`,
`enum` and `typedef` is defined, so `type` and `data` directives can name it. A
directory contributes its `*.h` files in name order.

```bash
cat > curl.h <<'EOF'
typedef void CURL;
typedef enum { CURLOPT_URL = 10002, CURLOPT_TIMEOUT = 13 } CURLoption;
CURL *curl_easy_init(void);
int curl_easy_setopt(CURL *h, CURLoption opt, ...);
EOF
unlace decompile ./curlish.so fetch --types curl.h
```

```text
-   v1 = curl_easy_init();                  +   h = curl_easy_init();
-   curl_easy_setopt(v1,0x2712,a0);         +   curl_easy_setopt(h,CURLOPT_URL,a0);
-   curl_easy_setopt(v1,0xd,0x1e);          +   curl_easy_setopt(h,CURLOPT_TIMEOUT,0x1e);
```

The header's declarations are applied before the `--assert` directives of the
same run, wherever the two flags stand on the command line, so an `--assert` on
the same function wins. A prototype for a function the binary does not have
does nothing. A function is typed by its own declaration only: declare `fetch`
in a header too (`int fetch(const char *url);`) to name its parameter and state
its return type.

A header's prototype has the weight of a `prototype` directive: it replaces the
signature unlace would otherwise give that function and every call to it, the
one DWARF or a built-in library table states included, and only an `--assert`
outranks it. unlace does not check it against the code. A header from another
version of the library, or one that declares a different function under a name
the binary also uses, still gives that function the declared signature:
arguments the code passes but the declaration lacks are dropped from the calls,
and a `void` return drops the value the callers use. Load the headers the
binary was built against. A type does not replace one the run already has: a
`struct`, `union` or `typedef` name that DWARF, a built-in table or an earlier
header defined keeps that definition, and the header's is reported as rejected.

**The built-in type library.** An x86-64 Linux ELF linked against glibc or musl
needs no header for libc itself: unlace carries the declarations of the C library
(1,447 functions, 347 records, 190 typedefs, generated from the musl 1.2.6
headers) and reads the ones the image imports; a glibc image is offered only the
entries glibc declares the same way (1,374 of the functions), and a static image,
which has no imports, only the functions FLIRT, FID or syscallwrappers named. `--option typelib off` turns that
off, and `--option typelib <file>` reads a library file of your own instead (the
format is described in `docs/spec/01-program-prep.md`; `scripts/typelib/gen_musl.py`
writes one). A function the library declared is still overridden by a header's
or an `--assert`'s declaration of it. A record the library already defined is
not redefined by a header: that definition is rejected with the usual warning,
so pass `--option typelib off` when your header's layout must win.

**IDA type libraries.** `--option typelib <file.til>` reads an IDA type library
(`gnulnx_x64.til`, `mssdk64_win10.til`, one exported from your own database) the
same way, on an image of any target: its function prototypes declare the
imports nothing else declared, and its records, enums and typedefs come with
them. Records are laid out from their members' sizes (a `.til` records no
offsets); a bit-field is a hole. With `--option tilenums on` an enum keeps its
enumerators, so a constant passed where a prototype takes one prints by name, as
Hex-Rays prints it (`_set_app_type(_crt_console_app)` instead of
`_set_app_type(1)`); off (the default) it is the integer of its width. A type the
library leaves to a base library it depends on is not available, so the entries
that name it are skipped; pass the library that defines it instead. A file is
told apart from a text library by its `IDATIL` header.

**Macros of an IDA type library.** A `.til` also keeps the SDK's `#define`s,
but no prototype in it says which ones a parameter takes. With
`--option tilmacros on` (off by default), a slot of a documented Windows API that
takes one set of them (`CreateFileW`'s access, share mode, disposition and
attributes, `VirtualAlloc`'s allocation type and protection, `HeapAlloc`'s
flags, `MessageBox`'s style and result, `GetStdHandle`, `WaitForSingleObject`'s
timeout and result, `IsProcessorFeaturePresent`, `GetLastError`'s result and the
rest listed in `docs/spec/01-program-prep.md`) is typed with an enum of that
set, valued by the library's own macros:

```text
CreateFileW(a0,0x80000000,1,NULL,3,0x80,NULL);               // tilmacros off
CreateFileW(a0,GENERIC_READ,FILE_SHARE_READ,NULL,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,NULL);
MessageBoxA(NULL,lpText,s_406038,MB_TOPMOST|MB_ICONERROR);   // was 0x40010
if (IsProcessorFeaturePresent(PF_FASTFAIL_AVAILABLE))        // was 0x17
```

Flags print as the OR of the members that make them up exactly; a code (an
error, a disposition, a wait result) prints by name only when one member equals
it, and as a number otherwise. A local the value is passed through is declared
with the set's enum (`STD_HANDLE nStdHandle;`). A call's result is not
compared by name yet: the local that holds `GetLastError()` is declared `int`,
so `if (v1 == 0xb7)` stays a number unless you type the local
(`--assert 'type v1 WIN32_ERROR'` prints `ERROR_ALREADY_EXISTS`). Only the
libraries `UNLACE_TIL_DIR` or `--option typelib <file.til>` read carry macros,
so without them the option changes nothing.

The text must be preprocessed C. unlace runs no preprocessor on its own: it skips
`#` lines, so a header that needs its macros or its `#include`s expanded leaves
declarations that do not parse. **`--types-cpp <cc>`** runs your preprocessor
over each header first: the value is the command (`cc`, `clang`,
`'cc -I include -DNDEBUG'`), unlace adds `-E` when the command does not carry it,
and the header path goes last. A preprocessor that fails is an error. The
declarations of the headers it includes are loaded as well, and a rejection is
reported at the file and line the preprocessor's line markers give.

```bash
unlace decompile ./client fetch --types /usr/include/curl/curl.h --types-cpp cc
```

On a Mach-O, `--option sdktypes <SDK root>` does this for the SDK the image was
built against without naming a header: it preprocesses the umbrella headers of
the frameworks the image links and the `usr/include` headers that declare its
imports (with `clang`, or the `--types-cpp` command), and keeps the prototypes
of imported functions and every type. It reports one summary line on stderr
instead of a warning per declaration.

```bash
unlace decompile ./trustd SecTrustEvaluateWithError --option sdktypes ~/sdks/iPhoneOS16.5.sdk
```

A declaration that does not parse is reported on stderr with its file and line,
and the rest still apply; under `--json` it is a `rejected` row of
`assertions[]`, whose `directive` starts with `--types <file>:<line>:`. Such a
rejection never fails the run, under `--assert-strict` too.

```text
warning: --types bad.h:4: CURL_EXTERN CURL *curl_easy_init(void): rejected: Bad C syntax
```

What a header may say is what the `typedef` and `prototype` directives accept,
with a few spellings rewritten first: `__attribute__((..))`, `__asm__(..)`,
`__extension__`, `__restrict` and `_Noreturn` are dropped; a function body is
dropped and its declaration kept; an `extern "C" {` wrapper is transparent; an
enumerator value or an array bound that is an integer constant expression
(`(1 << 4) | 3`, `10000 + 2`, an earlier enumerator) is replaced by the value C
gives it (`0xFFFFFFFFu + 1` is 0, `1 << 31` is -2147483648), and one whose
value depends on the target's `long` (`~0UL`), on a `char` or `short` cast, or
on what C leaves undefined (`1 << 32`, a signed overflow) is not, so its
declaration is reported as rejected; an unsized array parameter (`char *argv[]`) is the pointer it is; and
`__builtin_va_list` is `void *`. Variable declarations are skipped. Not read,
and reported as rejected: `sizeof` in a constant expression, a flexible array
member, an anonymous struct or union member, and an empty parameter list
(`int f()`). Accepted wherever `--assert` is, with its limits: not with
`--jobs` above 1 on a whole-binary run.

**Paths containing spaces work (DIV-100).** This is the one surface that reaches the engine
through a console *script* rather than an in-process call, and the console reads a
filename with `s >> filename` — whitespace-delimited. An unquoted path with a space
therefore split into two arguments: `load file` took the head as a BFD target and
loaded the tail, and `openfile write` truncated the redirect at the split, writing
the C to a file named after the first component. The CLI now quotes a path that
needs it, and the console's `read_filename` accepts a double-quoted argument
(`\"` and `\\` are escapes inside quotes; any other backslash is literal, so a
Windows path survives either spelling). Unquoted paths parse exactly as before.
Hand-written console scripts and interactive `decomp_dbg` sessions get the same
grammar — quote the path when it contains a space:

```
load file "/home/u/test dir/a.out"
openfile write "/tmp/out dir/main.c"
```

`--language go` emits Go function signatures, declarations, operators and control
flow. The catalog option `--option outlang c|rust|go` selects the same output
plane; it and `--language`/`--option setlanguage` obey argument order. Go output
uses explicit width conversions, `unsafe.Pointer`/`uintptr` bridges and
`unsafe.Add` for pointer indexing. It can retain low-level helpers and incomplete
ABI/type recovery, so arbitrary output is not promised to compile. This selector
does not add Go multi-result, string, slice or interface recovery. `auto` still
selects Java for a DEX file, Rust for a detected Rust image and C otherwise,
including Go images.

**`--language auto|c|rust|java|go`** selects the output language. **`auto` is the
default and follows the binary**: a DEX file renders as Java, and a Rust binary renders as Rust, because unlace
already detects one (`unlace-analysis`'s `sourcelang` pass, the port of Ghidra's
`SourceLanguageAnalyzer`) and rendering it as C is worse in a way the reader has
to undo by hand (DIV-80). Detection is high-precision, not heuristic; an
unreadable file leaves C in place; and `--language c` always wins, so the policy
can only ever add a language. It lowers to the upstream `option setlanguage`, so
`--option setlanguage rust-language` is equivalent; an unknown name is an error
rather than a silent fall back to C. `decomp_all --json` reports the resolved
choice in a top-level `"language"` key. The same recovered function is rendered
through a different profile — types, structuring and analysis are identical —
producing `unsafe fn n(mut a0: i64) -> u32`, `let mut v: T;` declarations, Rust
primitive spelling, `x as T` casts, `loop`/`while c {}`, and `match v { A | B =>
{ … } _ => {} }`. The contract is `syn::parse_file` validity, not `rustc`
compilation: the output calls functions that have no definition and does no type
checking. Constructs Rust cannot express — an unstructured `goto` the structurer
could not remove, a C switch fall-through — render as a comment plus a diverging
`panic!("unlace: …")` so a lossy site is never mistaken for a translation. An
emitted `goto` marker is also **reported**: one `note:` line on stderr naming the
function and the count, and a per-function `unstructured_gotos` in the `--json`
record (`0` on a C render). The run still exits `0` with a `null` `error` — the
body either side of the marker is a translation, so this is a fidelity warning,
not a failed run. `--language c` spells the jump as a real `goto`; a P8
structuring option (`unlace catalog`) can remove it instead. `--language` also works on
`decomp_all`, and the Ghidra front-end pins its markup document to
C. The browser decompiler carries the same three choices in its **Language**
control. See `docs/spec/09-emission.md` §9.6. `--language-file FILE` prints through
a profile read from a TOML file instead
([Language files](#language-files---language-file)).
Omitting `--mode` selects `auto`: files below 500 KiB use `aggressive`, files
from 500 KiB up to 2 MiB use `reliable`, and files at least 2 MiB use `fast`.
The raw on-disk byte length is used, with exact cutovers at 512,000 and
2,097,152 bytes. `auto` also turns `ctypes` on at every size, so core types
print as C (`int`, `unsigned long`, `double`) whichever preset it selects; an
explicit `--mode reliable` keeps the catalog's `int4`/`uint8`/`float8`. A
partial access of a variable prints as a typed pointer access
(`((short *)&v1)[2]`) in every mode, the catalog default of `partialaccess`;
`--option partialaccess off` restores Ghidra's `v1._4_2_`. A later
explicit `--option` wins over the resolved preset.
Address-selected single-function decompilation suppresses a preset-provided
`fast_funcdisc` whole-image walk because the requested entry is already known.
Name selection suppresses it too on the first attempt, because a name the
loader or the remaining discovery already carries needs no whole-image walk to
resolve; that attempt then renders what `--addr` on the same entry renders. A
name that misses retries with the preset's walk restored, so a miss reports
what it reported before, and a placeholder spelling (`sub_<hex>`, `FUN_<hex>`,
`func_0x<hex>`) keeps the walk from the start, since its entry may exist only
because the walk found it. Explicitly spelling `--option fast_funcdisc on|off`
always wins. Only the text surface defers it; `--json` keeps the preset.

`--target <SLEIGH-language-id>` selects the decoder while a recognized object
container continues to own its section mappings and image base. `--target default`
requests automatic language selection, including the normal compiler-model fallback.
The decoder's instruction width, architecture and endianness need not match what
the container's header declares; for example, ELF32 can carry 16-bit x86 code. An
endian disagreement is reported on stderr and the requested decoder is still used.
This also permits a valid PE/COFF image whose machine value is newer than the object
parser's architecture table to load under an explicit language. PE/COFF machine
`0x01c2` is recognized directly as little-endian ARM32, including bare COFF
objects whose machine prefix the generic object parser does not recognize.

`--isa auto|arm|thumb` is available on `decompile`, `decomp_all`,
`decompile-graph`, `functions`, `disassemble`/`read`,
`strings`, and `xrefs`. It controls ARM32's per-address `TMode`
context, which a language id alone cannot select. `auto` is the default: unlace
uses ELF mapping/FUNC markers, Cortex-M metadata, and Thumb-specific PE/COFF
machine values when the resolved decoder is ARM32. These inferred hints preserve
an explicit non-ARM `--target`; explicit `--isa arm|thumb` still requires ARM32.
Explicit `arm` or `thumb` takes precedence over that metadata
during discovery, cross-reference analysis, and graph assembly as well as
decompilation. On ELF images without section headers, explicit ISA context covers
executable `PT_LOAD` ranges. Fixed-A32 languages without `TMode` accept `--isa arm`
without a context paint and reject `--isa thumb` with a target-selection diagnostic.
With no mode evidence, decoding uses the selected language's default context; use
`--isa` to select another mode. `--isa` is refused where it could not apply —
`strings --no-xrefs` decodes nothing, so the pair is a usage error rather than a
silently dropped flag.

### Language files (`--language-file`)

`--language-file FILE` (`decompile`, `decomp_all`) prints through a **language flavour**: a
TOML file that names one of the output languages as its base and overrides parts of that
language's profile. The base language's printer does the printing, so the analysis, the
types and the structure are the base language's; the file changes spellings and a few forms.

```toml
base = "c"                      # required: c, rust, go or java
name = "pseudo"                 # optional: the JSON document's language_flavour (default: the file stem)

[keywords]                      # how a keyword is spelled
if = "when"
else = "otherwise"
goto = "jump"

[operators]                     # how an operator is spelled; precedence and spacing stay
assign = ":="
boolean_and = "and"
boolean_or = "or"
boolean_not = "not "            # a prefix operator carries its own blank

[forms]
member = "rust-deref-paren"     # p->f prints as (*p).f
```

```bash
unlace decompile ./ptx.o swallow_file_in_memory --language-file pseudo.toml
#   when (((file_name) and (*file_name)) and ((*file_name != '-' or (file_name[1])))) {
#     v1 := (char *)read_file(file_name,0,&used_length);
#     (*block).start := v1;
#     when (not v1) {
#   label_400517:
#       ...
#     }
#   }
#   otherwise {
#     ...
#       jump label_400517;
```

The file names its base language, so `--language` does not apply with it, and an
`--option setlanguage` or `outlang` for another language is an error. A `--json` document
reports the base language in `"language"`. A run with a flavour adds `"language_flavour"`
after it: the file's `name`, or the file stem when the file has no `name`. The name must have
some text in it. Without `--language-file` the document has no `language_flavour` key. A `--jobs` worker and the console child of
`decompile` read the file again from the same path. In a console script the command is
`language file <path>`, after the `option` lines; a later `option setlanguage` renders the
built-in language again.

A field is overridable only for the base languages whose printer reads it from the profile at
every place it prints the construct (`docs/spec/09-emission.md` §9.6 says how that was
checked). Everything else is refused when the file is loaded, before the binary is, with the
field's name, and the command exits `2`:

```
error: --language-file pseudo.toml: keywords.retrun: unknown keyword (the keywords are: break, case, ...)
error: --language-file pseudo.toml: forms.member: unknown form "dot" (expected one of: c-arrow, rust-deref-paren)
error: --language-file pseudo.toml: forms.switch: the c printer cannot honour "rust-match": the switch was structured for what `break` leaves in the base language
error: --language-file pseudo.toml: caps.ternary: the c printer cannot honour false
```

| Table | Keys | Base languages |
|---|---|---|
| `[keywords]` | `continue`, `else`, `null`, `switch` | c, rust, go, java |
| | `break`, `default`, `if`, `return`, `while` | c, rust, java |
| | `goto` | c, go, java; rust with `forms.goto = "c-goto"` |
| | `case`, `do`, `for`, `true` | c, java |
| `[operators]` | `bitwise_and`, `bitwise_not`, `bitwise_or`, `bitwise_xor`, `boolean_and`, `divide`, `equal`, `greater_equal`, `greater_than`, `less_equal`, `less_than`, `modulo`, `shift_left`, `shift_right`, `shift_right_signed` | c, rust, go, java |
| | `boolean_not`, `boolean_or`, `boolean_xor`, `not_equal` | c, rust, java |
| | `minus`, `multiply`, `plus` | c, go, java |
| | `assign` | c, java |
| `[forms]` | `member`: `c-arrow`, `rust-deref-paren` | c |
| | `goto`: `c-goto`, `unrepresentable`; `label`: `c-colon`, `comment-only` | rust |
| `[caps]` | `implicit_bool_conditions = false` (what `--option truthycond off` does) | c |

A keyword key names the construct, and the base language gives the default spelling: in a
Rust flavour `switch` is `match`, `default` is the `_` arm and `null` is
`core::ptr::null_mut()`. `true` is the condition of an endless loop (`while( true )`).
`shift_right` is the logical shift and `shift_right_signed` the arithmetic one (both `>>` in
C, `>>>` and `>>` in Java); `minus` is the binary operator. Where the base language prints
two operators as one token (Go's `>>` for both shifts), set one of the two keys. A `[forms]`
or `[caps]` key set to the base language's own value is accepted and changes nothing.

What a flavour does not change: type names, declarations and type definitions (there is no
`[types]` table: the type speller belongs to the base language), punctuation (braces, `;`,
`,`, parentheses, `[]`), compound assignments and `++`, the conditional `?:`, unary minus,
`&` and `*` as address-of and dereference, casts, calls, an or of enum constants (`A|B`),
and anything a language's own emitters write as text (Rust's `loop`, `let` and `as`, Go's
`func` and `:=`). Identifiers are checked against the base language's reserved words, not
against the flavour's spellings. `decompile-graph` is C by contract
and refuse the flag.

In a Rust flavour, `forms.goto = "c-goto"` with `keywords.goto` and `forms.label = "c-colon"`
print the jump Rust has no statement for as a `goto` and its target as a label line, where
`--language rust` prints a `panic!` marker and a comment; such a document reports no
`unstructured_gotos`.

### UEFI TE images

UEFI TE images are recognized directly on `decompile`,
`decomp_all`, `functions`, `disassemble`/`read`, the
interactive console, and the browser front-end, which all load through one
dispatcher. The TE header owns the image base, entry point, and section
mappings; `--target` may select a compatible SLEIGH language but does not
reinterpret those addresses. Unlace applies the TE stripped-header bias to
section file offsets while retaining their original loaded VMAs. Recognition reads the `VZ`
signature, the machine word, and `StrippedSize`, so a file that merely opens
with those two letters keeps the headerless-image guidance. The retained
TE header, section table, and padding are mapped read-only from
`ImageBase + StrippedSize - 40` up to `ImageBase + BaseOfCode`; the file backs
that region only up to the first section's adjusted raw offset, and the
alignment slack behind it reads as zero, so an ordinary 0x200-file-aligned
image loads. Unlace validates that the file-backed part lies inside the file and
that no section's raw data starts inside the section table. It validates the two data directories and every other
header/section/file range before allocation, and seeds the container entry as
the initial function using the active `namestyle`. A `bytes` assertion or
console `override bytes` can replace a complete span within one TE mapping,
including its zero-filled virtual tail; a span crossing the mapping boundary is
rejected without changing any bytes. A nonzero section `VirtualSize` bounds its
mapped extent even when `SizeOfRawData` includes file-alignment padding; a zero
`VirtualSize` falls back to the raw extent, and a virtual tail beyond the raw
bytes is zero-filled but never folded to a constant, since the image carries no
copy of it.

Language selection uses the same machine table as PE: `ARM`, `ARMTHUMB_MIXED`,
and `ARMNT` all select the Thumb-2-capable `ARM:LE:32:v8` language, with the
UEFI calling conventions as the compiler model (C/cdecl for IA-32, the UEFI x64
convention for x64, AAPCS for AArch32, AAPCS64/LP64 for AArch64); an explicit
compatible `--target` can request another model. The ARM decode-mode policy is
one table shared with the PE loader: `ARMNT` declares a wholly Thumb stream on
every container, `ARM` may interwork on every container, and machine `0x1c2` is
read the way its container family names it — `THUMB` on a PE (painted wholly
Thumb) and `ARMTHUMB_MIXED` on a TE (interworking). Where the policy leaves the
mode to the entry bit, on a TE or a PE alike, an odd entry proves Thumb at the
entry alone, and the entry-reachable Thumb walk carries that mode
along the flow reachable from the entry, after any byte overlays:
fall-through, direct branches, and direct `BL` calls, while an interworking
`BLX` target keeps the mode its own encoding selects. Exactly the instruction
ranges the walk decoded are painted Thumb, so A32 code elsewhere keeps its mode.
The walk covers only the bytes the file backs, does not fall through past a
direct call to a callee the loader already knows never returns, and decodes
with the language's own context writes suppressed, so an interworking `blx`
cannot flatten the Thumb code above its target.
The walk is bounded at 4096 instructions; reaching the bound keeps the ranges
walked so far, reports that once on stderr, and leaves the unreached code at the
language default. `--isa thumb` paints the whole image when it is wholly Thumb.
Unsupported machines and target
width/data-endianness conflicts are explicit errors.

A TE image has no `object`-crate view, so the discovery passes that re-parse the
input (`listing`, `aif`, `funcstart_patterns`, and the other Listing consumers)
do not run: `functions` reports the container entry plus any declared
boundaries, and every TE load says so once on stderr rather than leaving an
inventory of one to be inferred. For the same reason `strings`, `xrefs`, `decompile-graph`, and
the graph-backed `--summary` and `--reachable-from` filters reject a TE with a
capability error naming the supported commands. `--slice` names a Mach-O fat
slice and is ignored, as on any thin image. Project exports retain the TE entry
(reported through the inventory, at its even address) and the named section
table.

### DEX files

A `.dex` file (Android bytecode, `dex\n035`..`039`) or an `.apk` loads like any
other image: the file is mapped at address 0, every method with code is a function
named `pkg::Class::method` (a method name shared by several overloads gets
`_<addr>` appended), and its DEX prototype is its signature. The output
language defaults to Java (`--language c` gives C).

```bash
unlace functions classes.dex | head -3
#   0x350	demo::Hello::isHello
#   0x368	demo::Hello::add
#   0x37c	demo::Hello::callMany
unlace decompile classes.dex 'demo::Hello::greet'
#   String greet(String a0)
#   {
#     StringBuilder v1; // resultreg | v0 | v2
#     v1 = new StringBuilder();
#     v1 = v1.append("Hello, ");
#     v1 = v1.append(a0);
#     return v1.toString();
#   }
```

Method, field, string and type references resolve through the DEX constant
pool, a method's arguments are read from its input registers, and
`sparse-switch` tables are recovered (`--option dexmodel off` and
`--option jumpassist off` show the raw SLEIGH lifting instead). An allocation
and the constructor call that initializes it print as one `new T(args)` when
they sit together in a basic block; `--option javanew off` prints the bytecode's
two steps, `v = new(T); v.<init>(args);`. The language is `Dalvik:LE:32:DEX_Android12`; `--target` selects another
`Dalvik:` language. An APK loads directly: its `classes.dex`, `classes2.dex`, ...
are inflated and mapped one after another, each at a 64 KiB boundary, so one
run covers the whole app and a call from one file into a class of another
prints by name. CDEX, ODEX, OAT and VDEX files load the same way (a VDEX must be
version 027); see `docs/spec/01-program-prep.md`.

### MS-DOS MZ executables

A DOS `.EXE` (an `MZ` header that is not the stub of a PE, NE, LE or LX image)
loads without `--raw-image`. unlace places the load module at segment 0x1000
(linear 0x10000), applies the relocation table, and seeds discovery from the
header's `CS:IP`, decoding as `x86:LE:16:Real Mode:default` unless `--target`
names another language:

```bash
unlace functions GAME.EXE --json            # the entry, (0x1000+CS)*16+IP, then discovery
unlace decompile GAME.EXE 0x2b580 --addr
unlace decomp_all GAME.EXE
```

Addresses are linear real-mode addresses, `segment * 16 + offset` with the load
segment added. The decoder is told the entry's code segment and the segment of
every relocated far call or jump target that lies inside that segment (below
the next segment the image names), so a near branch wraps inside its segment as
the CPU's does. Only the load module is mapped: the header, any
overlay past the image size, and the uninitialized memory the header asks for
are not. The call sweep that widens discovery past the entry reads the module's
relocations (`mzsweep`): a far call counts only through a
relocated segment word, and a call decoded among zero fill, or to a target that
does not open with code, is data in a far data segment rather than a function.
A file packed with PKLITE or LZEXE loads too, but its code is the
decompressor stub and a packed body, so unlace says so on stderr; unpack it first
(`unlace unpack` for PKLITE, for example `deark -m lzexe` for LZEXE).
A program linked with Microsoft's or Borland's 8087 emulator carries its float
instructions as `INT 34h`-`3Dh`; when the load module holds emulator code,
unlace decodes them as the x87 instructions they stand for (`--option fpuemu
off` keeps the interrupts, `on` forces the decode, for example on a
`--raw-image` `.COM` program).
Each function starts with DS holding the data segment the startup code loads
into it (the linker's DGROUP, read off the entry code at its first call, when
the rest of the startup keeps it there), so a near data access prints as the
global at its linear address (`dat_3dfbe`) instead of a DS offset
(`*(short *)0x308e`); the entry point itself starts with the PSP in DS, and a
routine the startup calls with another segment in DS starts with DS unknown.
`--option mzdgroup off` leaves DS unknown, for a program that runs functions
with other segments in DS.
`decompile`, `decomp_all`, `functions`, `disassemble`/`read`
and the console support MZ input; `strings`, `xrefs`,
`decompile-graph` and the graph-backed `--summary`/`--reachable-from` need an
object-file view and refuse it with a capability error, as for a TE.

### WebAssembly modules

A `.wasm` module (`\0asm`, binary version 1) loads directly. It has no addresses
of its own, so unlace lays it out as one flat 32-bit image and lowers each
function body from stack form to register form at load:

```bash
unlace functions module.wasm                # defined functions, then imports
unlace decompile module.wasm mul_add
unlace decomp_all module.wasm
unlace disassemble module.wasm mul_add      # the lowered records
unlace read module.wasm 0x10000 --bytes 64  # linear memory, data segments placed
```

| Address | Contents |
|---|---|
| `0x00000000` | linear memory 0: a memory address in the program is the address printed |
| `0x80000000` | code, one lowered body after another |
| `0xd0000000` | globals, 16 bytes apart |
| `0xe0100000` | tables of code addresses (`table0`, or the table's export name) |
| `0xf0000000` | imported functions: named call targets with no body |

Function names come from the `name` section, then the export, then the import
field, and are demangled. Parameters print as `a0`, `a1`, ...; a variable's storage comment names
wasm locals (`l3`) and operand-stack slots (`s0`). `br_table` prints as a
`switch`, `call_indirect` as a call through `table0[i]`, and a frame taken from
the `__stack_pointer` global as stack locals. `disassemble` and `raw-pcode` show
the lowered form: one 16-byte record per operation, with the wasm mnemonic,
branch and call targets as addresses, and the records the lowering adds (`param`,
`zero`, `arg`, `result`, `retval`, `move`, `br_unless`, `br_table.default`).

A body that uses an instruction outside the supported set (SIMD, reference
types and table instructions, exceptions, atomics, passive segments), a
function type with more than one result, or more locals or stack than the
language names, decompiles to `unsupported();`. The load says how many on
stderr and why the first one was refused:

```
[unlace wasm] m.wasm: 2 of 310 function bodies were not lowered and decompile to an unsupported() call; the first is function 17, which uses instruction 0xfd
```

A module decodes only as `Wasm:LE:32:default`; `--target` with another language
is an error. A 64-bit memory, or a memory whose minimum is above 2 GiB, is
refused. `decompile`, `decomp_all`, `functions`, `disassemble`/`read`,
`raw-pcode` and the console support wasm input; `strings`,
`xrefs` and `decompile-graph` need an object-file view and refuse it with a
capability error, as for a TE.

### PS-X EXE, N64 ROM, a.out, Amiga hunk and PEF executables

These five formats load without `--raw-image`; the header supplies the
language, the load address, the entry and, where the format has them, symbols
and relocations:

```bash
unlace functions GAME.EXE                    # PS-X EXE: MIPS R3000 LE at t_addr, entry pc0, gp set
unlace functions game.z64                    # N64 ROM (.z64/.v64/.n64): boot segment at the header entry
unlace decompile a.out main                  # a.out: m68k, i386, SPARC or ARM, by machine id
unlace decomp_all prog                    # Amiga hunk load file: hunks relocated from 0x10000
unlace decompile app.pef main                # PEF (classic Mac OS, PowerPC): TOC in r2, imports named
```

| Format | Language | Mapped | Names |
|---|---|---|---|
| PS-X EXE | `MIPS:LE:32:default` | text at `t_addr`, bss | none |
| N64 ROM | `MIPS:BE:64:64-32addr` | up to 1 MiB from ROM 0x1000 at the header entry, less 1 or 2 MiB for the two IPL3 revisions that move it | none |
| a.out | by machine id | text, data, bss; undefined symbols of an object | `nlist` symbols |
| Amiga hunk | `68000:BE:32:default` | every hunk, one after another from 0x10000 | `HUNK_SYMBOL` |
| PEF | `PowerPC:BE:32:default` | code and data sections from 0x10000000, one slot per import | exports, imports, traceback tables |

`--target` names another language (an a.out for a 68000 without the 68020
addressing modes, say). An N64 ROM maps only the segment its boot code copies;
code that segment loads later from elsewhere in the ROM needs `--raw-image`
with the address it runs at. A relocatable a.out object loads at 0 with its
m68k or i386 relocations applied; SPARC and ARM relocations are not. A PEF
function knows its TOC at entry, so its globals resolve, but not after a call
into another fragment, where `r2` is reloaded from the stack. A relocation or
pattern program unlace cannot follow is cut short and reported on stderr.
`decompile`, `decomp_all`, `functions`, `disassemble`/`read`
and the console support these inputs; `strings`, `xrefs`,
`decompile-graph` and the graph-backed `--summary`/`--reachable-from` need an
object-file view and refuse them with a capability error, as for a TE.

### Headerless raw images

`--raw-image` loads a file that has no object header. It is separate from
`decompile --raw`, which still means “also print raw p-code.” A raw image must
name its decoder with `--target <SLEIGH-language-id>`, map file offset zero with
`--base <address>`, and supply at least one numeric entry. `decompile` uses its
positional address; the other supported commands accept repeatable `--entry` or
`--addr` values.

```bash
unlace decompile payload.bin 0x4001 --raw-image \
  --target ARM:LE:32:v4t:default --base 0x4000 --isa thumb

unlace functions payload.bin --json --raw-image \
  --target ARM:LE:32:v4t:default --base 0x4000 \
  --entry 0x4001 --isa thumb
```

The whole nonempty file is one contiguous executable `CODE` mapping. Base and
entry values use the selected language's address units, so address `1` in a
two-byte word-addressed code space selects file byte offset `2`. The mapping is
checked for arithmetic and address-space overflow, and an entry outside its
half-open range is rejected. Duplicate entries collapse. ARM32 raw input requires
`--isa arm|thumb`; odd ARM function pointers are normalized to their underlying
even byte address before validation. Other addresses retain every input bit, so
an odd ARM data or property address still selects the odd byte.

An x86 real-mode image (`x86:LE:16:Real Mode`) also needs its code segment, the
CS that a linear address is CS*16 + IP in. A file that ends inside the first
64 KiB runs with CS 0 (a `.COM` program at `--base 0x100`, a boot sector at
`0x7c00`); any other file of at most 64 KiB is one segment that starts at its
base paragraph (`--base 0xf0000` is `F000:0000`). A larger file states no
segment: its near branches past the first 64 KiB decode as the linear sum of
the next address and the displacement, until a far call or jump names the
segment of its target.

Raw images carry no symbols, so there is no object-backed discovery tier to
run; `rawdiscover` sweeps the executable bytes for direct call
targets and hands them, with the seeds, to the ordinary recursive descent, so
`functions` reports what the image calls rather than only what you typed:

```bash
$ unlace functions fw.bin --json --raw-image \
    --target Cortus:LE:32:APS3:default --base 0x80000000 --entry 0x8000010c
#   "count": 556
```

`--entry` therefore seeds the load without *selecting*: an unfiltered
`decomp_all` decompiles the discovered inventory, not just the seed. `--addr`
still does both, so it remains the way to narrow a raw run to named addresses; a batch run
given only `--addr` seeds says so on stderr (`[unlace raw] --addr selects: ...`).
A function no direct call reaches and no seed names is still undiscovered;
`--define-function` asserts it. Named `--functions`, section-relative selectors
and `--slice` are rejected. Support covers `decompile` (text and JSON),
`decomp_all`, `functions` (`--summary` and `--reachable-from` included),
`decompile-graph`, `xrefs`, `strings` and `crypto` (the
last three take `--raw-image --target T --base VMA --entry VMA` too). For a
byte-addressed target the call graph, the analysis passes and the scanners
read an ELF view of the image (`objectview`); a word-addressed target (AVR,
PIC) gets no such view, so `--summary` and `--reachable-from` stop there with
an object-parse error, and `decompile-graph` with `decompile-graph needs a
byte-addressed --raw-image target`. `disassemble`/`read` take no
raw-image flags. A headerless file used without `--raw-image`
reports the required raw-image command shape, including when its first byte is
`<`; only a parsed document containing `<binaryimage>` is treated as XML. Quoted
console filenames preserve paths containing whitespace; the interactive spelling
is `load raw <target> <base> <entry[,entry...]> <filename>`, where the target may
be quoted too, as the DOS target needs: `load raw "x86:LE:16:Real Mode:default"
0x0 0x70 dazzle.exe`.

**Failure contract (DIV-45).** A function whose decompile pipeline aborts is
*loud*:

- **exit code `1`** — the same code as a run-level error (no such function, no
  architecture, no C at all). Exit `0` means the pipeline completed.
- **stderr** carries `error: decompilation failed for <fn> in <binary>:
  <reason>`, followed by `note: decomp_dbg stderr:` and the console's own
  stderr (the panic line and its source location), truncated at 2000 chars.
- **stdout still carries the recovered shell**, whose body comment names the
  same reason: `/* WARNING: decompilation failed: <reason> */`. A shell with
  the generic `/* WARNING: structured blocks unavailable (structuring
  declined) */` means the pipeline *ran* and produced no structured blocks —
  a different failure.
- **a render past the budget prints nothing**: when printing runs past what
  the drive left of `--max-fn-seconds`, the console's `print C` refuses, stdout
  is empty, and stderr carries `error: decompilation failed for <fn> in
  <binary>: per-function decompile budget exceeded (<N> s) in rendering C` and
  the `--max-fn-seconds` note.

**Load and analysis failures (DIV-90).** `unlace decompile` runs the engine in a
subprocess, so it recovers *why* a run failed from the console transcript — and
reports it in the same words `decomp_all` (and `project analyze`), `functions` and
`decompile-graph` use, so one failure reads identically from all of them:

- **the binary could not be loaded** — `error: could not build an architecture
  for <binary>: <reason>` (e.g. `Non-global scope has empty name`, `No sleigh
  specification for x86:LE:64:default`, `not in recognized object file format`),
  exit `1`. The older `could not build an architecture for <binary>
  (unsupported/!recognized binary)` is now only the fallback for a transcript
  that carried no reason at all.
- **the analysis commit failed** — `error: read symbols (analysis commit)
  failed: <reason>`, exit `1`, **and no C**. The console keeps its session alive
  after a failed `read symbols`, so C *can* still be rendered, but from a program
  whose debug facts were applied only up to the failing step and cannot be
  re-committed; that C used to be printed with exit `0`, indistinguishable from a
  binary with no symbols at all. Naming whichever analysis pass is implicated
  is the way to get a run through.

The abort itself is not fatal to the console session (`decomp_dbg` prints
`Skipping <fn>: <reason>` and keeps going, so datatest `<stringmatch>` rules
still evaluate); the CLI is what turns it into a non-zero exit.
`decomp_all` / the WASM front-end are unaffected: a
failed function stays a per-function `error` record and never aborts the batch
(its text now carries the real panic message instead of `panic with non-string
payload`).

### Raw Cortex-M dumps and firmware containers

A headerless Cortex-M flash dump needs none of `--target`, `--base`, `--isa`
or `--entry`. Before `decompile`, `decomp_all` and
`functions` parse their arguments, the binary (the first argument) is probed
for a Cortex-M vector table (`unlace_analysis::loader::firmware::cortexm`): an
initial stack pointer in SRAM, Thumb handler pointers into the Code region, and
IRQ vectors up to the first word that is neither zero nor such a pointer. The
base is the 0x1000-aligned address the most (handler, dummy-handler instruction)
pairs vote for, else the first common flash base that holds every handler,
else the 0x1000-aligned page below the lowest handler. The
run then gets `--raw-image --target ARM:LE:32:Cortex --base <base> --isa
thumb`, for `decomp_all` and `functions` every handler as an `--entry` (unless an
`--entry`/`--addr` was given; `decompile` still takes its function argument),
a `--define-function <addr>=<Name>_Handler` per handler (`IRQ<n>_Handler`,
`Default_Handler` for a target several IRQs share), and the two Device memory
regions of the ARMv7-M/ARMv8-M map (`0x40000000+0x20000000`,
`0xe0000000+0x20000000`) as `--assert volatile`, so a peripheral
read-modify-write survives. A line on stderr reports what was found. An
explicit `--base` turns the probe off; an explicit `--target` does too, unless
it is a 32-bit little-endian ARM one and `--raw-image` is given as well, in which
case the probe keeps that target instead of adding `--target ARM:LE:32:Cortex`. Object files (ELF, PE, TE, Mach-O,
archives) are never probed.

```sh
$ unlace decomp_all stm32.bin
[unlace firmware] Cortex-M vector table: base 0x8000000, initial SP 0x20005000, 4 handlers, reset 0x8000174
// Function: Default_Handler @ 0x80000e0
...
```

**Containers.** A file that is not an object file is also tried as a firmware
container (`unlace_analysis::loader::firmware::containers`). A flat one is
flattened into a temporary raw image (removed when the run ends) and given the
arguments its header states; one that wraps an object file (the Qualcomm row)
hands that file on to load as an ordinary object:

| container | recognized by | processor | base / entries |
|---|---|---|---|
| U-Boot legacy uImage | magic `27 05 19 56` | `ih_arch` (ARM, AArch64, x86, MIPS with the byte order that finds more `jr ra` (`--target` on a tie), PowerPC, SH, SPARC, m68k, Xtensa, RISC-V RV64 unless the payload's code clearly lacks RV64-only encodings) | `ih_load`, `ih_ep` (odd ARM entry: Thumb); gzip payloads inflated, at most 256 MiB |
| Intel HEX | every line a checksummed `:` record | `--target` or the Cortex-M probe | lowest address; type 03/05 records |
| Motorola S-record | every line a checksummed `S0`-`S9` record | `--target` or the Cortex-M probe | lowest address; S7/S8/S9 |
| uClinux bFLT v4 | `bFLT` | `--target` (the header states none) | 0; header entry; GOT and relocations rebased past the 64-byte header |
| Qualcomm MBN / SBL / GPT image | SBL codeword, MBN header, `EFI PART` | the wrapped ELF's | the ELF is loaded as is |
| MediaTek `md1img` | chained `0x58881688` section headers | MIPS32 LE (a nanoMIPS `md1rom` is reported: no SLEIGH spec decodes it) | `md1rom` at 0x90000000; `md1_dbginfo` (LZMA) symbols name functions |
| PC BIOS / flash image | the last 16 bytes are a far jump to segment F000+, a near jump or a backward short jump (after `nop`/`wbinvd`) | `x86:LE:16:Real Mode` | the last 128 KiB below 1 MiB, entry F000:FFF0, `CS` tracked per 64 KiB segment; with `--target x86:LE:32:...` the whole flash ending at 4 GiB, entry 0xFFFFFFF0 |

A flat image whose processor the container does not state is probed for a
Cortex-M vector table like a raw dump. With an `avr8:` `--target` and no
`--entry`/`--addr`, a flat or raw image's AVR vector table (`jmp` or `rjmp` per vector from
word 0, `unlace_analysis::loader::firmware::avrvectors`) gives the entries: the reset and
interrupt handlers.

**`--svd FILE|DEVICE`** imports a CMSIS-SVD device description
(`unlace_analysis::loader::firmware::svd`): each peripheral with registers becomes a structure
`<NAME>_Type` (registers as members, clusters flattened into
`<cluster>_<register>`, `dim` arrays expanded, overlapping alternates dropped,
gaps as reserved bytes, odd-width or misaligned registers as byte arrays; a
`derivedFrom` peripheral reuses its base's type, or with registers of its own
gets a type merging them over the base's),
declared at its base address as a typed global with a volatile range over its
registers, and each `<interrupt>` names the Cortex-M handler of that IRQ
`<NAME>_IRQHandler`. The access then reads `USART1.DR = 0x78;` instead of
`dat_40011004 = 0x78;`. The peripherals are declared for an ELF or other
object file (an ESP image, the ELF a container wraps) as well; only the handler
names need a raw dump's vector table.

When no file of that name exists, `--svd` names a device whose description unlace
bundles (`svd_devices.br`): 180 parts from the vendors' Apache-2.0 and BSD-3-Clause
device packs, STM32 F0, F3, F4, F7, G0, G4, H7, L0, L4 and WB (Keil packs), SAM D21
and D51 (Microchip), nRF51, nRF52, nRF53 and nRF91 (Nordic) and RP2040 (Raspberry Pi).
A part number finds its family's description: `--svd STM32F405RG` reads `STM32F405`,
`--svd STM32F051K8` reads `STM32F0X1` (an `X` in a bundled name stands for any one
character), `--svd nrf52840` and `--svd rp2040` read theirs; an unknown name lists the
bundled parts of the same family. The STM32F1 pack states no licence, so its parts
are not bundled.

### Espressif (ESP32 / ESP8266) application images

An ESP application image (`E9`, a segment table; what `esptool elf2image` and
an ESP-IDF build write as `<project>.bin`) is loaded by every subcommand as
it is, not flattened: each segment is mapped at its load address with the
properties of the chip's memory region it loads into (DROM read-only data,
IROM/IRAM read-only code, DRAM and RTC writable data), and the header's entry
seeds function discovery. The processor follows the chip id: Xtensa (ESP32,
S2, S3, ESP8266) or RISC-V (C2, C3, C5, C6, C61, H2, P4).

The `esprom` option (default `auto`) names the calls into the chip's mask ROM
and marks its peripheral registers volatile, for esp32, esp32s2, esp32s3,
esp32c2, esp32c3, esp32c6, esp32h2 and esp8266. A ROM function names its call
sites only; it has no bytes, so `unlace functions` does not list it.
`--option esprom <chip>` applies a chip's ROM names to another input of the
same firmware: its ELF, or a `--raw-image` dump of one segment whose code is
also asserted `readonly` (an Xtensa call reaches the ROM through a literal,
which folds only from read-only bytes). `--option esprom off` applies nothing.

```sh
$ unlace decompile hello_world.bin 0x400d6f04 --addr
[unlace esp] hello_world.bin: ESP application image (esp32, 6 segments, entry 0x40081220)
  ...
  memcpy(&v2,a1,0x10);
```

```sh
$ unlace decomp_all stm32.hex --svd STM32F401.svd
[unlace firmware] Intel HEX: 516 bytes at 0x8000000, ...
[unlace firmware] Cortex-M vector table: base 0x8000000, ...
[unlace firmware] SVD MINI_F4: 3 peripherals, 1 interrupts
```

The registers every Cortex-M core has need no SVD: on a Cortex-M image
(a probed dump, `--target ARM:LE:32:Cortex` or `ARM:LE:32:v8-m`, or an ELF
whose build attributes state the M profile) the System Control Space is
declared from built-in CMSIS-Core layouts, so `SCB.VTOR`, `NVIC.ISER[n]`,
`SysTick.CTRL` and the MPU, FPU, DWT, ITM, FPB and debug registers read as
members (`--option cortexmscs off` leaves the raw addresses). An SVD
peripheral at one of those addresses replaces the built-in block.

## `unlace project analyze` / `unlace functions` — whole binary, machine-readable

`decompile-all` was removed; it exits 2 with a pointer to what replaced it. The whole-binary
engine now has two entry points. `unlace project analyze <binary>` runs it and stores every
function in the project file, which `unlace project export` reads back; this is the surface to
use, and a rerun only decompiles what the file does not already hold. `project analyze --json`
stores the run and also prints the whole-binary document (the project file keeps each function's C
text, not the rest of a JSON record: variables, storage, tokens, the C syntax tree). `unlace
decomp_all` is a hidden subcommand that runs the same engine as a one-shot, printing to stdout and
storing nothing; the `--jobs` workers, the tests and the scripts drive it. Everything below that
says `decomp_all` describes the engine, and every one of its options and selection flags works on
both entry points.

```bash
unlace project analyze ./a.out                           # decompile everything into ./a.out.unlace
unlace project analyze ./a.out --refresh                 # redo it, ignoring what is stored
unlace project export ./a.out.unlace --c -o out.c        # the stored C, one file
unlace project export ./a.out.unlace --c --function main # one stored function
unlace project query ./a.out.unlace 'select name, address from decompiled'
unlace project query ./a.out.unlace --analysis 'select name from functions'  # idb-rs tables
unlace functions ./a.out --summary --json                # where do I start?  (~1 KB)
unlace project analyze ./a.out --json                    # every CODE-backed function, stored too
unlace project analyze ./a.out --functions main,parse --json
unlace project analyze ./module.o --addr .text+0x660 --json
unlace functions ./a.out --json                          # full callable-symbol inventory
unlace functions ./a.out --sort size --limit 10          # the ten biggest functions
unlace functions ./big.bin --json --jobs 16              # the same answer, 16 decode lanes
unlace decomp_all ./a.out --reachable-from main --json    # only what main touches
unlace decomp_all ./a.out --json --jobs 12            # 12 processes (see the --jobs contract)
unlace decomp_all ./a.out --functions main,parse --json
unlace decomp_all ./a.out --json                      # every CODE-backed function
```

The whole-binary surface (the benchmark + LLM path). Runs **in-process**
(`unlace_console::engine::bootstrap_from_object` → `commit_pending_analysis` → loop
`decompile_func` + `print_c`), loading + analyzing the binary **once** instead of
`unlace decompile`'s subprocess-per-function (≈10×+ faster on a many-function binary).

`--rules FILE` (repeatable) adds the p-code rewrite rules of a TOML rule file to every function's
run, in every `--jobs` worker too; see *`--rules FILE`* below.

`decomp_all --header FILE` also writes the recompile header the printed bodies compile against:
the recompile prelude (scalar and `undefinedN` typedefs, p-code helpers), the type definitions
the bodies name, an `extern` declaration for every global they name by address, and a prototype
for every decompiled function and every callee they call. The bodies then leave their type
definitions out, since the header has them, so `#include "FILE"` followed by the C on stdout is a
translation unit. It is C-only, needs a serial run (`--jobs 1`, because the type block is built by
the decompiling process), and is refused with `--project` (and so on `project analyze`), whose
stored bodies have no header beside them. The semantic suite (`tools/semantic`) compiles each
function under test this way.

### Triage — narrowing the run

An unfiltered whole-binary answer is only usable if the caller can narrow it
*before* it is produced: a 211 KB PE crackme is 1,150 functions and **5.9 MB** of
`decomp_all --json`, which is more context than the question is worth. Both
surfaces therefore take the same selection flags, and they choose which entries
the run *has* — `decomp_all` decompiles only what survives them, so narrowing
is what makes the run cheap as well as small.

| Flag | Selects |
|---|---|
| `--filter REGEX` | functions whose name — or any alias — matches (unanchored [Rust `regex`](https://docs.rs/regex) syntax; `(?i)` for case-insensitive) |
| `--min-size N` / `--max-size N` | functions whose inventory `size` is within the inclusive bound |
| `--reachable-from <name\|0xaddr>` | the named function plus everything it reaches through the call graph |
| `--sort addr\|size\|name` | ordering — `addr` (default) ascending, `size` **largest first**, `name` ascending; every key breaks ties on the address, so a narrowed run is reproducible |
| `--limit N` | keep the first N after sorting |

Filters compose (they intersect), and a selection that matches nothing is an
answer, not a failure: it exits 0 with `count: 0`. The zero-discovery verdict
below stays attached to *discovery*, so it can never fire because a filter was
too narrow. `--filter` / `--min-size` / `--max-size` / `--limit` are pure
inventory arithmetic and cost nothing extra; `--reachable-from` additionally
walks the program once.

That verdict counts **bodies**, not inventory rows, on `functions` and
`decomp_all` alike. The inventory keeps an import pointer slot as an entry so
that a call to an import renders its name, and an image can consist of nothing
else: a NEOLite-packed PE that flags every section `INITIALIZED_DATA|READ|WRITE`
enumerates its six imported Win32 names and not one body. The six names are still
listed — they are what the packed stub is going to call, which is exactly what a
caller wants from that file — and the run still reports the failure:

```console
$ unlace functions ./packed.exe --json
{"binary":"./packed.exe","count":6,"total":6,
 "error":"no functions discovered in ./packed.exe: its entry point 0x4f7001 lies in
          section .NEOpack, which the image does not flag executable -- pass
          `--define-function 0x4f7001` to decompile there anyway",
 "functions":[{"name":"GetProcAddress", …}, …]}
$ echo $?
1
```

`--reachable-from` is the "what does the entry point actually touch" question,
answered with **`unlace xrefs`' own reference edges** (`unlace-analysis`'s
`listing::xrefs`) rather than a second call-graph model that could disagree with
them. A call, a tail jump, and an *address-taken function pointer* all count as
edges — the third one matters: on a glibc ELF `_start` reaches `main` only
through the pointer it hands `__libc_start_main`, and a callback registered with
`CreateThread` or `atexit` is likewise code the caller reaches. A `call qword ptr
[__imp_X]` reaches the import it names, so a Windows program's API calls are
edges like any other. A materialized
address that does not land on a known function entry is a string or a global, not
a callee, and is not an edge. The operand resolves as a name first and only then
as bare hex, so a function genuinely called `abc` is never read as `0xabc`. A
name that resolves to nothing exits 1.

On the 211 KB PE above, pointing `--reachable-from` at the one function that
references the challenge prompt (found with `unlace xrefs --to` on the string) cuts
the run from 1,036 decompiled functions to 307 — **5,943,701 bytes / 11.5 s down
to 876,577 bytes / 2.5 s**, with the answer still inside it. Adding `--min-size
256 --sort size --limit 10` brings it to 115,667 bytes / 1.8 s.

Buffered `decomp_all` and `decompile-graph` make scalar address arguments
compatible with character-pointer parameters declared by other successful
functions in the same output. This conversion adds a cast without narrowing
the local variable. It also applies to filtered selections, `--jobs`, and
`--option protoorder off`; the option below controls inference. A callee omitted
from the output supplies no declaration for this conversion. A single-function
`decompile` does not perform this batch reconciliation.

### `--option protoorder` — decompile callees first (on by default)

`decomp_all` used to decompile in address order, so each function was typed
from its own evidence and what one function recovered about its parameters never
reached the calls to it. It now orders the run by the call graph — callees before
callers — and each callee states the types its own recovery found for the callers
still ahead of it, so a call's arguments carry the types the callee actually has.
The output is still emitted in address order; only the decompile order changes.

```bash
unlace decomp_all ./fmt | grep sub_3700          # unsigned long sub_3700(FILE *a0,char *a1)
unlace decomp_all ./fmt --option protoorder off  # unsigned long sub_3700(FILE *a0,unsigned long a1)
```

The default value is `cycles`, which states ONLY types: nothing is locked, so no
call gains an argument and every call recovers its own argument list as `--option
protoorder off` does. The one argument a call can lose is a trailing register
argument that `argclobber` (on by default) drops when the callee's stated list and
its body both say nothing reads that register; under `cycles` that can now happen
at a call to a recursive function too.

A recursive function states its types too: a cycle has no callee-first order, so
its members are decompiled once each, the ones something outside the cycle calls
last, and each states what it recovered as it finishes.
`--option protoorder types` is the same without recursive functions, which then
state nothing, so every caller of a self-recursive string walker such as gnulib's
`quotearg_buffer_restyled` keeps an integer where the walker takes a `char *`:

```bash
unlace decomp_all ./cp | grep 'sub_a6db('                            # void sub_a6db(char *a0,char *a1,char *a2)
unlace decomp_all ./cp --option protoorder types | grep 'sub_a6db('  # void sub_a6db(unsigned long a0,unsigned long a1,long a2)
```

A stated type is one more vote about the value passed, not a declaration the
argument is converted to: where the caller's own evidence wins, the argument
renders exactly as it does with the option off. Where the vote
wins, the spelling can change beyond the type: a constant it makes a pointer
prints with a cast (`caller((unsigned char *)0x402000,3)`), a character pointee
it guesses can split a wide constant store into character stores of the same
bytes (any other pointee narrower than a constant the caller stores through the
pointer refuses the vote), and an unsigned vote can make a parameter unsigned. The vote is refused outright where the caller
knows better: the argument is the address of a stack object (a pointer vote
there would re-lay the frame), the value comes from a declared parameter or a
global, another call reads the same value as a different kind of thing (pointer,
integer, float), the value or its register disagrees with the vote about being
a float, a pointer vote lands on a constant inside a function's code (a Thumb
function address would print as `&sub_8130[1]`), or what the caller loads and
stores through a pointer disagrees with the pointee the vote would give it. `--option protoorder lock` also states the callee's recovered ARITY,
which collapses a caller that over-recovered but fabricates parameters where the
callee's own recovery over-counted; it is opt-in for that reason.
`UNLACE_PROTOORDER_TRACE=1` prints what each function stated, or why it declined.

It is a whole-binary surface only: `unlace decompile` forks one `decomp_dbg` per
function and cannot see what another function's decompile stated, so the two
surfaces may disagree about a call's argument types. A run narrowed by
`--functions`, `--addr` or a triage filter, one that selects a single function,
or a `--raw-image` run, decompiles in address order and builds no call graph,
unless the option is given by name; then it orders the selection and says on stderr that a callee
outside it states nothing. An explicit `--option protoorder` is refused alongside
`--jobs N` (a statement is per-load state that does not cross a worker process);
a `--jobs` run that does not ask for it states nothing and says so on stderr, so
its output can differ from the serial run's (see the `--jobs` contract below).
`--option calleereginputs custom` (a callee-saved register argument on 32-bit
Windows, decided over every caller and callee of the image) rides the same
whole-binary run: it is refused alongside `--jobs N`, a narrowed or
single-function run says on stderr that it decides nothing, and
`decompile-graph` warns that it has no effect.

`--option protoorder off` restores the old schedule. `decompile-graph` decompiles one
function per row, so it does not take the order; it produces the option-off output and
says so on stderr when the option is asked for explicitly, rather than accepting it
silently.

### `--option calleevote` — what every caller passes (on by default)

The callee-first run also works the other way. After the pass, a parameter a
function typed only as `void *` or `long` takes the type every call to it passes,
when that is one committed pointer (a record with a layout — a synthesized
`struct_N` or one the program declares — or a `char *`) and every caller is a
direct call the call graph knows: a function
whose address code takes, or the image stores as an aligned pointer-width word, has
callers nobody can list and states nothing. A name with no layout is not a
commitment: `FILE *` is voted only where the shell carries its fields
(`--option libctypes glibc`). The callee is decompiled once more
with that type as a vote its own uses can refuse. That second decompile is the
option's whole cost, so a function's printed length is what redoing it charges:
the redo pass may reprint 5% of what the first pass printed, shortest function
first, and one printing at most 32 lines is redone even once that is spent.
The default value `fields` also reads a one-field getter's lone field as a record field, for a function
whose callers are all known direct calls; a `qsort` comparator reads a field
the same way but keeps its `void *`.

Only an x86-64 image qualifies. The call graph reads one instruction at a time,
and on AArch64, ARM, MIPS, PowerPC, RISC-V and i386 PIC a function's address is
built from two instructions it does not join, so there, in a relocatable object
(`.o`), and in an image without section headers the option changes nothing. An
address kept as an offset from another one (a 32-bit offset table, a relative
vtable) is not seen either, and neither is a function pointer at an unaligned
offset of a packed struct in an image with no dynamic relocation for it.

```bash
unlace decomp_all ./calleevote_x86_64 --option calleevote off | grep peek_used   # long peek_used(void *a0)
unlace decomp_all ./calleevote_x86_64 | grep peek_used                           # long peek_used(struct_1 *a0)
```

`types` states only the callers' types; `off` restores the one-way run. Like
`protoorder` it needs the callee-first pass, so it is inert on `unlace decompile`,
a narrowed or `--jobs` run, and under
`--option protoorder off`.
`UNLACE_CALLEEVOTE_TRACE=1` prints each decision and its reason.

### `--option callbacktype` — the prototype of the slot a callback is passed to (on by default)

A function reached only through a function pointer has no call site of its own,
so neither direction above reaches it. The library declares it anyway: `qsort`'s
fourth parameter is `int (*)(const void *, const void *)` and `signal`'s second
is `void (*)(int)`. When a function's address is handed to one of 23 such slots
(`qsort`, `bsearch`, `signal`, `atexit`, `pthread_create`, `scandir`, `nftw`,
`tsearch`, `glob` and the rest; the list is in `docs/spec/04-calls-and-prototypes.md`),
the run parks that declaration on it and decompiles that function again, after
every other function has been decompiled. Nothing else changes: every other
function, a direct caller of the callback included, prints exactly what it
prints with the option off. A declaration that is exactly the signature the body
already printed is not parked:

```bash
unlace decomp_all ./callbacktype_x86_64 --option callbacktype off | grep -E '^(int|void).*(by_key|on_int)\('
# int by_key(int *a0,int *a1)
# void on_int(void)
unlace decomp_all ./callbacktype_x86_64 | grep -E '^(int|void).*(by_key|on_int)\('
# int by_key(void *a0,void *a1)
# void on_int(int a0)
```

The declaration closes the parameter list, so it has to be exactly right. It is
refused when a declared prototype already exists (DWARF, `--assert`, the library
tables), when two slots disagree, when the address goes anywhere the slots do
not explain (exported, stored in data, a relocation target, used a second time
by the body that registered it), and when the function's own body contradicts
the declaration: more inputs than it declares, fewer while something also calls
the function directly, an input or a returned value wider than the declared
storage (a `struct ctx *` routine cast into `signal`'s `int` slot, a `long`
comparator cast into `qsort`'s), a `void` slot on a body that returns a value, a
value-returning slot on a body that computes none, or a computed value narrower
than the declared return whose upper bytes the machine code does not clear on
every path (a `char` comparator that is `mov (%rdi),%al; sub (%rsi),%al` leaves
the rest of `eax` as its caller left it). A direct call the caller already
printed refuses it when it passes another number of arguments than the
declaration (clang -O0 passing an `idiv` remainder left in `rdx`, clang -O2
forwarding its registers untouched and printing no argument), uses a result the
declaration does not return, or reads more of the return register than the
declared return holds; so does a direct call from code the run did not
decompile. A handler that never reads
its signal number and that nothing calls directly does gain the parameter, as
DWARF gives it; `--json` exports it with empty `line_numbers` and `addresses`.

Only an x86-64 image qualifies, for the reason `calleevote` gives. Like
`protoorder` it needs the callee-first pass, so it is inert on `unlace decompile`,
a narrowed run, under `--option protoorder off`,
and on a `--jobs N` run that does not name it; naming it alongside `--jobs N` is
refused. `UNLACE_CALLBACKTYPE_TRACE=1` prints each park or refusal and its reason.

`UNLACE_ENTRY_TRACE=1` prints on stderr every function entry and function symbol a
load-time or Listing-consumer analysis pass commits, with the pass id
(`entry-source: <pass> entry 0x...`); `UNLACE_ENTRY_TRACE=0x4024d0` prints only that
address. It says which source put a function in the inventory.

On x86-32 Windows, `UNLACE_CALLEEPURGE_DEBUG=1` traces the callee walk behind
`calleeargs` and the proven callee pops on stderr. Each walk prints the address
where it first gives up on a property (a budget, an undecodable or computed
jump, an unplaced stack access, a stack address live at a call, an unbalanced
or disagreeing return, a fall into another entry), every nested call that
states no extent, and one summary line. Each call site prints the extent it was
given, or that it got none.

### `unlace functions --summary` — orientation in one call

```bash
unlace functions ./crakersme.exe --summary --json    # 2,820 bytes
```

The first call to make on an unknown binary: it answers *where do I start*
without emitting a function list at all, let alone pseudocode.

For an explicit Rust signature comparison on a linked x86-64 ELF image:

```bash
unlace functions ./fmt --summary --json --rust-signature-manifest ./rust-signatures.json
```

The manifest identifies an external corpus, the candidate profiles to compare,
and the exact bytes of each signature bank. Relative paths resolve from the
manifest's directory. Nothing is downloaded, renamed, or used to relax compiler
ABI/layout guards. Matching runs once against the image's final accepted Listing.

```json
{
  "corpus": {"identity": "angr/flirt_signatures", "pin": "<immutable corpus revision>"},
  "candidates": [{"version": "1.88.0", "optimization": 3}],
  "signatures": [
    {"path": "inline/1.88.0-O3.sig", "sha256": "<64 lowercase hex digits>",
     "version": "1.88.0", "optimization": 3, "bank": "inline"},
    {"path": "no-inline/1.88.0-O3.sig", "sha256": "<64 lowercase hex digits>",
     "version": "1.88.0", "optimization": 3, "bank": "no-inline"}
  ]
}
```

Unknown or duplicate JSON fields, duplicate candidates/banks/files, invalid
versions or optimization levels, unrequested profiles, unreadable files, and
SHA-256 mismatches are errors. Both banks must be present for every requested
candidate before the report can select a unique profile. An omitted bank is
reported as `incomplete`; a listed file that cannot be read is an error.

Only this flag adds the top-level `compiler_provenance` and
`rust_signature_profile` fields. Compiler provenance retains raw `rustc_records`
and embedded Rust `source_commits`; a compatible signature profile is a separate
measurement. The profile report contains the manifest hash, corpus identity/pin,
verified source paths/hashes, candidate and bank scores, matched addresses/names,
and `status`: `unique`, `ambiguous`, `incomplete`, `no_matches`, `no_candidates`,
`unsupported`, or `unavailable`. Only `unique` has a `selected_profile`; ties have
`tied_profiles`. A unique best score does not prove the compiler's nominal version.

`comment_profile_hint` optionally suggests a complete requested O3 profile
from consistent stable ELF `.comment` records. The `basis` is `exact_version`,
`same_minor` for an older patch in the same minor, or `newer_than_available`
when the compiler's minor exceeds the requested O3 range for that major.
Prereleases and gaps within that range omit the hint. Compatibility scoring
and any use of matched names require their own signature evidence.

The flag requires `functions --summary --json`, cannot be repeated, and does not
accept raw images, slice/target/ISA selection, image-selection options, assertions,
or function-definition overrides. Unsupported image formats or unavailable
analysis retain an explicit report status instead of guessing a profile.

Use `unlace rust-signatures check --json` to check a locally provisioned corpus
without opening an image. An explicit `--manifest PATH` overrides the default
manifest. The default is `unlace/rust-signatures/x86_64/linux/manifest.json` in
the user data directory. On Linux this is an absolute `XDG_DATA_HOME` or
`$HOME/.local/share`. macOS uses `$HOME/Library/Application Support` and Windows
uses `LOCALAPPDATA`.

The check verifies the manifest's format, hashes and banks. It returns
`ready` and exits zero when both banks are present for every requested profile.
`absent`, `incomplete` and `invalid` exit nonzero. A validated manifest's
inventory includes the corpus identity, manifest hash and the profile and
verified bank counts. Install the manifest and its bank files locally before
checking them. Analysis still takes an explicit manifest path for either
reporting or application.

To apply names from a manifest you trust, request application separately:

```bash
unlace functions ./fmt --json --apply-rust-signatures ./rust-signatures.json
unlace decompile ./fmt '<recovered raw symbol>' --apply-rust-signatures ./rust-signatures.json
unlace decompile ./fmt 0x154a20 --json --apply-rust-signatures ./rust-signatures.json
```

Application requires a complete comparison and a unique positive profile. Only
exact raw symbol/address pairs accepted by both banks of that profile become name
proposals. Existing loader and metadata names, name ownership, and conflicting
FID/FLIRT matches still take precedence. Caller function declarations and
assertions retain their precedence. This supplies names only; it does not infer
compiler identity, types or ABI layouts, and it leaves the JSON schema unchanged.

The manifest is evaluated once before function selection. Inventory and
single-function text/JSON use the same analysis defaults, including discovery
when selecting an address; explicit `--option` choices still apply. Unsupported
images, incomplete or ambiguous profiles, and absent bank agreement are errors.
`--apply-rust-signatures` cannot be repeated or combined with the report-only
flag. It rejects archive inputs before member listing, selection or fan-out, as
well as byte overlays, raw images, slice/target/ISA/image-selection changes, `--jobs` values other than `1`, and batch/project/graph commands. Single
function application uses the in-process engine for text and JSON and rejects
`--raw`, `--regions`, `--trace`, `--kassert`, `--decomp-dbg`, and `--engine`.

```json
{"binary":"…","count":1150,"total":1150,"error":null,"warnings":[],
 "summary":{"entry":{"name","address","address_hex"},
            "main":{"name","address","address_hex"},
            "reachable_from_entry":334,"no_callers":714,"code_bytes":171971,
            "size_buckets":[{"bucket":"0","min_size":0,"max_size":0,"count":114}, …],
            "largest":[{name,address,address_hex,aliases,size}, …],
            "runtime":[{id,version,hint,actionable}, …],
            "limits":{"maxinstruction":100000,"jumptablemax":1024,
                      "over":[{name,address,address_hex,size,instructions,
                               over_maxinstruction,
                               switches_over_jumptablemax:[{address,address_hex,cases,read}]}]}}}
```

- `entry` is the **image's declared entry point** (a PE `AddressOfEntryPoint` is
  the CRT startup, not `main`), named with unlace's best name for it, or `null`
  when the format declares none. Always a virtual address: a Mach-O `LC_MAIN`
  states its entry as a `__TEXT`-relative file offset, and it is rebased here
  (`0x1000005b0`, not `0x5b0`).
- `main` is the program's own entry function: the first of `main`, `wmain`,
  `WinMain`, `wWinMain` the inventory names (as a name or an alias), or `null`.
  On a stripped PE that name comes from the CRT-startup scan, which
  follows the in-image CRT startup to the function it calls, so `entry` and
  `main` together answer both "where does the image start" and "where does the
  program start". The text form prints it as `main\t0x<addr>\t<name>`.
- `reachable_from_entry` counts *discovered* functions the entry point reaches,
  and is `null` when there is no entry point or nothing was decoded at it (a
  packed image); `no_callers` counts *selected* functions that no CALL site
  references — the roots and the dead code. Both come from the same xref edges
  `--reachable-from` walks.
- `size_buckets` partitions the whole extent domain (`0`, `1-15`, `16-63`,
  `64-255`, `256-1023`, `1024-4095`, `4096+`), so nothing falls between buckets;
  `max_size` is `null` on the open-ended one.
- `largest` holds the `--limit` biggest functions, 10 by default.
- `warnings` lists the loader's header repairs for this image (a dropped ELF
  section table, a repaired PE DOS `e_magic`, a clamped PE data-directory count),
  one string each, in the order they were applied — the same lines the run prints
  on stderr, without the `[unlace] ` prefix. Empty for a well-formed image.
- `limits` names the selected functions a decompile would hit an engine budget
  on, measured off the same reference walk and never by decompiling.
  `instructions` counts the function's own descent: fall-through, branches and
  the switch cases the walk read, stopping at every other inventory entry. Code
  two functions share (a gcc `.cold` fragment that jumps back into its parent)
  counts for both. Counting stops at `maxinstruction + 1`, so a function over
  the budget reports exactly that; raise `--option maxinstruction` to measure
  further. `over_maxinstruction` is `instructions > maxinstruction`.
  `switches_over_jumptablemax` lists each dispatch whose table is longer than
  the live `jumptablemax`, under the function whose extent contains it: `cases`
  is the count its range check states (`null` when there is none and the read ran
  into the ceiling), `read` how many entries were followed (`0` when the ceiling
  is below the two entries a table needs). Both ceilings honour `--option`, so
  re-running with a higher `jumptablemax` reads the whole table and re-measures
  the body it reaches. On the in-repo MSVC fixture, whose one switch has four
  cases:

  ```console
  $ unlace functions pe_switchdelta_x86_64.exe --summary --json --option jumptablemax 2 | jq -c .summary.limits
  {"maxinstruction":100000,"jumptablemax":2,"over":[{"name":"sub_140001040","address":5368713280,
   "address_hex":"0x140001040","size":128,"instructions":16,"over_maxinstruction":false,
   "switches_over_jumptablemax":[{"address":5368713309,"address_hex":"0x14000105d","cases":4,"read":2}]}]}
  $ unlace functions pe_switchdelta_x86_64.exe --summary --json --option jumptablemax 4 | jq -c .summary.limits
  {"maxinstruction":100000,"jumptablemax":4,"over":[]}
  ```

  The text form prints the same under a `limits` line.
- The triage flags apply: `--summary --reachable-from main` summarizes just that
  subgraph. `count` is what was selected, `total` what discovery found.
- `runtime` names what wrapped or built the image when native decompilation is
  not the whole answer, one `{id,version,hint,actionable}` row each (`[]` for an
  ordinary image):

  | `id` | Recognized by | `hint` |
  |---|---|---|
  | `dotnet` | PE data directory 14 (CLR header) non-zero | `managed .NET assembly: decompiled from its CIL method bodies; a body the lift does not cover is marked unimplemented` (not actionable), or with `--option cil off` or `--target`: `managed .NET assembly: native decompilation shows only the stub; the default `--option cil on` without --target decompiles its methods` |
  | `nativeaot` | an ELF with sections named `__managedcode` and `.dotnet_eh_table`, or a PE that exports `DotNetRuntimeDebugHeader` or has `.unbox` and `.modules` sections; `version` is the ILC release in the `.comment` section | `NativeAOT (ILC 10.0.2) image: native code from C#; decompiles as native C, but method names need the .dbg sidecar or a NativeAOT metadata tool` |
  | `pyinstaller` | the `MEI\x0c\x0b\x0a\x0b\x0e` CArchive cookie; `version` is its Python version | `PyInstaller bundle (Python 3.12): extract with pyinstxtractor-ng` |
  | `nuitka` | `NUITKA_ONEFILE_PARENT` / `__nuitka_binary_dir` | `Nuitka-compiled Python: …; extract a onefile payload with nuitka-extractor` |
  | `autoit` | `AU3!EA06`/`AU3!EA05` in a PE | `AutoIt compiled script: extract the script with autoit-ripper` |
  | `upx` / `neolite` / `pklite` | `UPX0`/`UPX1` sections, `UPX!` in the first 4 KiB or a UPX PackHeader; the NEOLite stub; a PKLITE stub at the DOS entry point | `UPX packed: run 'unlace unpack'` |
  | `twinbasic` / `vb6` | `twinBASIC` / an `MSVBVM60.DLL` import name in a PE | the runtime model and what to use for P-Code |
  | `go` / `rust` | the toolchain verdict the loader already makes | informational (`actionable: false`); a `rust` row says `Rust binary (rustc 1.95.0): …` when the compiler is known |

  A `rust` row carries two more facts. `version` is the compiler release: the
  `rustc version` record of `.comment` (prerelease suffix kept, `1.89.0-nightly`),
  or, when the image has no such record, the stable release whose commit its
  standard library source paths name (`/rustc/<commit>/library/...`); `null`
  when neither identifies one release. `crates` lists the registry dependencies
  the image names in `registry/src/<index>/<crate>-<version>/` source paths, as
  sorted `{name,version}` rows (`[]` when it names none). Only crates that left
  a source path in the image appear, so the list is a lower bound.

  The PE walk does not insist on the `MZ` magic, so an image whose DOS header
  was damaged is still named even though it does not load. Every other
  subcommand that takes a binary (`decompile`, `decomp_all`,
  `decompile-graph`, `map`, `functions`, `disassemble`, `read`,
  `xrefs`, `strings`) prints each *actionable* row as one line on stderr before
  it runs, so a `--json` stdout stays the document:

  ```
  note: ./chat_client: PyInstaller bundle (Python 3.12): extract with pyinstxtractor-ng
  ```

  `--summary` prints no note unless the load itself fails; the text form lists
  the rows as `runtime\t<id>\t<hint>` lines, each `rust` row followed by one
  `crate\t<name>\t<version>` line per crate.

Without `--json` the same measurements print as tab-separated lines. `--summary`
is accepted on `decomp_all` too, where it short-circuits the decompile loop
entirely — asking where to start must never cost a whole-binary decompile. Both
surfaces load through the `functions` (inventory) driver bundle for it, so the
numbers a caller orients by are the ones `unlace functions` reports.

### The JSON documents

`--json` emits
`{binary,count,functions:[{name,address,address_hex,aliases,object_location,size,code,error,
unstructured_gotos,warnings:[{kind,message,line,address}],
line_mappings:[{line_number,addresses}],variables:[{name,type,kind,arg_index,
stack_offset,size,line_numbers,addresses}],types:[{name,definition,size}]}]}` (`unlace functions --json` emits
`name`/`address`/`address_hex`/`aliases`/`object_location`/`size` per function; with
`--reachable-from`, which already walks the image, it also carries a top-level `limits`
object shaped like the `--summary` one over the listed functions, and the key is absent
otherwise, so the plain listing never pays for the walk). A record whose entry a
`--define-function` or `--assert function` declared also carries
`declared: {bytes: mapped|partial|unmapped}`, and a document in which a declaration is
not wholly mapped carries a top-level `notes` array of the stderr `warning:` sentences
(see `--define-function` above; the `--summary` document puts them in its `warnings`).
Neither key appears in a run that declared nothing.
A run whose FID pass was given a database (`unlace_fid_db`) also carries a top-level
`fid_databases` array saying whether it was loaded or why not (see `unlace fid` below).
`object_location` is `null` for linked images and undefined imports; for a relocatable
definition it is `{section_index,section,offset,offset_hex}`. A record selected (`--addr` or `--functions`)
inside another function's extent also carries `interior_to` (see `unlace decompile`
above): `{name,address,address_hex,offset}` of the function that holds it. `count` is what the
`functions` array holds. `unlace functions --json` also carries `total`, the count
before any triage narrowing; `decomp_all --json` carries `total` only when a
triage flag actually narrowed it, so an unfiltered whole-binary document — the one
the decbench backend and `unlace decompile --json` read — carries the same keys as
before plus `unstructured_gotos`. That is how many jumps in `code` the Rust
back-end had no form for and rendered as a diverging `panic!` instead of a
translation; it is `0` on every C render, and a non-zero one is also spoken as a
`note:` on stderr. It does not change the run's verdict — a record with a
`null` `error` and a non-zero `unstructured_gotos` is usable output with named
lossy sites, which is what makes it worth filtering or re-running on.
`warnings` lists the analysis warnings the engine wrote into `code` as
comments, one `{kind,message,line,address}` per warning in the order it wrote
them, so a consumer can tell a truncated body from a clean one without parsing
the C. It is always present, `[]` for a function with none and for a failed
one. The entries come from the engine's own warning records, not from the text:
a comment that only spells a warning (an `--assert comment` reading
`WARNING: ...`, a storage comment, the original name a Rust or Go render keeps
above the prototype) is never listed. `message` is the engine's text less its
`WARNING: ` marker (`Subroutine does not return`, `Bad instruction - Truncating
control flow here`), the same under both `warnstyle` values, though `inline`
prints it as a slug; `line` is the 1-based line of `code` carrying its comment,
which joins to `line_mappings`. `address` is where the engine recorded a body
warning: the bad instruction, the unresolved indirect jump, or the address a
flow cut at the budget, out of bounds or into unmapped memory went to (for
`unmapped-flow` no instruction is there; its `message` names the one that
flowed there). A header warning carries the function's `address`; `address`
is `null` only for `structuring-declined`, the printer's own note on a body it
has no structure for. `kind` is a stable code: `bad-instruction` and
`unimplemented-instruction` for decode failures; `instruction-limit` for a flow
cut at the instruction budget; `jump-as-call`, `jump-as-return` and `jumptable`
for an indirect jump left unresolved or a jump table only partly recovered;
`out-of-bounds`, `unmapped-flow` and `funcboundflow` for flow that left the
function's extent or the mapped image; `weak-relocation` for a reference to an
undefined weak symbol in a relocatable object whose null check could not be
modeled; `structuring-declined` for a body the printer could not structure; the slug
`warnstyle inline` prints for any other warning it abbreviates (`no-return`,
`tail-call`, `branch-flip`, `return-dupe`, `inlined`, ...), less its ` xN`
count; the producer tag of a unlace warning (`calltrampoline`, `overlapbranch`,
`tailcallframe`, ...); and `other` for the rest. With `--option honestgaps on`
two losses that are otherwise silent are listed too: `notmodelled` for an
instruction SLEIGH has no p-code for, stepped over as a no-op under the
`ignoreunimplemented` policy (its `message` names the instruction), and
`debuginfo` for a DWARF register local the decompile could not bind (a header
warning naming the local), and `withheldproto` for a prototype the load withheld
(a library signature declaring a `float` or `double` on a target that does not
return a `double` whole, or a DWARF signature naming a type that could not be
built), in the header of its own function and at each call to it. The document's top-level `warning_kinds` totals the
records' warnings by `kind`, keys in byte order, so a harness can rank a run's
gaps without walking every record; it is always present, `{}` for a run with
no warnings. Like `unstructured_gotos`, a
warning does not change the verdict: `error` stays reserved for a function that
failed to decompile, and the exit status is the same with or without warnings.
Which warnings are written at all is `--option warnlevel all|caveats`. The default
`all` writes every one. Under `caveats` three kinds are neither printed nor listed: narration of a
readability rewrite after which the C means the same (`branch-flip`, `tail-call`,
`return-dupe`, `crossjump-dupe`, `early-return`, `switch-return`, `ite-dedupe`,
`ternary`, `else-flattened`); a `no-return` on a call to a function that is
no-return by name (`exit`, `abort`, `__assert_fail`, ...); and a `jump-as-call`
whose target is fixed, such as a PLT stub's `jmp *slot`. A `no-return` on any
other callee and a `jump-as-call` through a computed target still print.
`caveats` is the setting for a project export an agent or a reader will scan: on a
stripped `/usr/bin/ls` it takes the export's warning comments from 709 to 37, and the
C with its comments stripped is unchanged.
A variable's `kind` is `arg` for a parameter, `stack` for a local with a frame
offset, and `register` for a local the C declares outside the stack frame (a register,
a temporary, or a value with no storage of its own). A `register` row carries the
declaration's own name, so it joins to its declaration line in `code`, and its type
spelled as the other rows spell theirs (`char[16]` for `char v1 [16];`); its
`stack_offset` and `arg_index` are `null`.
`line_mappings` maps 1-based
lines in `code` to sorted, unique machine-instruction VMAs. Variable `line_numbers`
come from the printer's `varref` tokens; variable `addresses` are the union of the
mapped instruction addresses on those lines. Both are empty when no backed use is
emitted. The references are captured from Unlace's markup emitter and resolved against
the live p-code IR, rather than inferred from the rendered text. The ordinary
plain-text renderer still produces `code`, so its bytes are unchanged.
Reported variables are joined to native varrefs by ABI or stack storage and recovered
high-variable identity; a `register` row by the high-variables its declaration covers. Multiple high-variable fragments are combined only when they
share the reported name and their stack storage lies inside the reported variable's byte
range, or when a stack-address constant names its base. This lets element uses contribute
to an array's evidence without crediting a same-named fragment from another frame object;
ambiguous name-only matches stay empty.

Per-function `size` is the entry's byte extent, and both surfaces report the same
number with the same meaning — it is an **inventory** fact, measured without
decompiling, so `unlace functions --json` alone is enough to rank a binary's functions
by weight (the "decompile the three biggest functions" first move costs one call, not
a whole-binary run). It is an **upper bound**: the address-contiguous clip from the
entry to the next entry, or to the end of the containing CODE section, whichever comes
first — so inter-function alignment padding is counted in. Against ELF `st_size` over
the 1428 symbolized-fixture functions with ground truth it is never short, exact for
231, and overshoots by a median of 8 bytes (worst 52). An entry in no CODE section — an
import pointer slot, an undefined external — reports `0`, as does a function whose
extent could not be measured. An image with no usable section table at all (a
sectionless ELF; a corrupt one the loader recovers from the program headers) is clipped
against its executable load segments instead, so the last entry of a segment runs to
the end of that segment rather than to the end of a `.text` — looser, but still an
upper bound, where every entry used to report `0` and `--min-size 1` discarded the
whole binary. An MS-DOS executable or a `--raw-image` x86 real-mode program has no
section table, and its one CODE range is the whole load module, data segments
included, so there the extent ends where the function's flow does: from the entry to
the end of the last instruction reached from it before the next entry, calls not
entered, a call to a no-return function or a DOS exit ending its path, a fall-through
or jump into another entry ending it too (a conditional branch into one is followed,
as the decompiler follows it), and a `cs:` switch table followed to its cases. The
span is still contiguous from the entry and never longer than the clip: a switch
table between reached instructions counts, one laid out after the last instruction
(as Turbo C and Borland C place theirs) does not. An entry whose flow meets a
computed branch nothing resolves keeps the clip, and an address past the end of its
function's flow reports `0`. A caller needing the exact body must still decompile.

Per-function `code` can include whole-batch inference and pointer-argument casts
that standalone `unlace decompile` cannot derive (elsewhere, see the injected
defaults below). `error` isolates a single failed function, and `variables`
(params in ABI order + DWARF/stack locals) feed type-recovery
scoring. `--no-vars` leaves `variables` empty but still emits function line mappings;
the empty array is indistinguishable from a function with no variables, which is
what `--omit variables` below is for.

**`--tokens`** (`decomp_all --json` and `decompile --json`) adds the token
source map of `code` to every record: `tokens` and `tokens_error`, the records the
browser's study view ships (`docs/web-integration.md`), from the same code
(`unlace_console::inspect::FuncDetail`). The default document is unchanged; the
flag is opt-in because of the map's size: with it the document of a whole binary
is 3.5 to 7.4 times as long (six fixtures).
`tokens` lists every token of `code` in reading order as
`{line,col,len,kind,color,text}`: `line` is 1-based, `col` and `len` are in UTF-16
code units, and `text` is exactly the `len` units of that line at `col`. Every
code unit of `code` that no token covers is a space, so the tokens of a line
joined with their gaps rebuild it. `kind` is `syntax`, `variable`, `value`,
`op`, `funcname`, `type`, `field`, `comment` or `label`, and `color` the
printer's highlight class (`keyword`, `comment`, `type`, `funcname`, `var`,
`const`, `param`, `global`, `none`, `error` or `special`). A token carries more
where it stands for something:
`address` and `address_hex`, the instruction it came from (the same addresses
`line_mappings` holds for its line); `callee` and `callee_hex`, the entry of the
function a call's name refers to; `var`, the index of the variable's row in this
record's `variables` (absent under `--no-vars` and `--omit variables`); `decl`, where a
declaration token sits (`function`, `return`, `param`, `local`); `type`, the type
a type token spells; `global` and `global_hex`, the address of the global data a
token names. `tokens_error` is `null` when `tokens` is the map; when the map
does not rebuild `code` exactly, `tokens` is `[]` and `tokens_error` says why, so
a drifted map is never shipped. A record without `code` has `[]` and `null`.
The casts a whole-binary C run adds after the render, to a scalar address passed
where the callee declares a character pointer, are in the map as a `(`, a `type`
token and a `)`. The map crosses `--jobs N` unchanged: a worker ships it in its
result frame, so `--tokens` with `--jobs` is the same document as with `--jobs 1`. Over the 1,399
ELF, PE and Mach-O fixtures of the repository that load without `--target`
(47,205 function bodies), every map rebuilds its code and `code` is identical
with and without the flag; a run executes 1.1-2.4% more instructions with it.

```bash
unlace decompile ./sample.elf sum_to --json --tokens
#   "code": "long sum_to(int n)\n{\n  long acc; // stack - 0x10\n ...",
#   "tokens": [
#     {"line": 1, "col": 0, "len": 4, "kind": "type", "color": "type", "text": "long",
#      "decl": "return", "type": "long"},
#     {"line": 1, "col": 5, "len": 6, "kind": "funcname", "color": "funcname",
#      "text": "sum_to", "decl": "function"},
#     ...
#     {"line": 8, "col": 4, "len": 3, "kind": "variable", "color": "var", "text": "acc",
#      "address": 4482, "address_hex": "0x1182", "var": 3},
#     ...],
#   "tokens_error": null
```

**`--storage`** (`decomp_all --json` and `decompile --json`) adds a `storage`
list to every variable row: where the variable lives in the machine, and when.
It is opt-in for the same reason: with it the document of a whole binary grows by
46-103% (73% over six fixtures) and the run executes 0.8-2.5% more instructions;
without it the document and the cost are what they were. Each entry is one piece of
storage, `{space,register,offset,size,ranges}`: `space` is the address space's
name (`register`, `stack`, `ram`, ...); `register` is the name of the smallest
register that contains the piece, lower case, and `null` where there is none, as
outside the register space; `offset` is the
signed frame offset of a stack piece (the stack pointer at the function's entry
is 0, as for `stack_offset`), the address of a `ram` piece, and the register's
offset in the register space otherwise; `size` is in bytes. `ranges` lists the
instruction address ranges `{start,end}` (`end` not included, sorted, disjoint)
in which that piece holds the variable: on entry to every instruction in them
the variable is live (written before, read there or later) and the piece still
has its value on every path there. A register stops holding a variable at the
next instruction that writes it, whether or not that write shows in the C, and
at a call whose convention does not preserve it; a variable that is in its frame
slot and loaded into a register is in both until one of them changes. A row's
declared home (a parameter's register or stack slot, a frame row's slot) is
always listed, with empty `ranges` when no instruction has the variable live in
it, as for a parameter the function never reads. Locations inside the declared
home (an element of an array, a field of a structure) count as the home. The
pieces are in `space`, `offset`, `size` order. The rows are the `variables` rows,
so `--no-vars` and `--omit variables` leave nothing to carry them; a parameter
and the frame slot it is spilled to are two rows of one name, and each lists its
own declared home and the pieces the variable's instances give. `--jobs N`
carries the list unchanged. It describes the decompiler's variable, which is not
always the source's: where the compiler keeps one source variable in a frame slot
and in a register, the C can have two variables for it. The algorithm, its
limits and its measured agreement with DWARF location lists are in
`docs/spec/06-variables-and-merge.md` ("Variable storage").

```bash
unlace decompile ./sample.elf sum_to --json --storage
#   int i; // eax | stack - 0x14        for (i = 1; i <= n; i = i + 1) { acc += i; }
#   {"name": "i", "type": "int", "kind": "stack", "stack_offset": -20, "size": 4, ...,
#    "storage": [
#      {"space": "register", "register": "eax", "offset": 0, "size": 4,
#       "ranges": [{"start": 4477, "end": 4490}, {"start": 4493, "end": 4498}]},
#      {"space": "stack", "register": null, "offset": -20, "size": 4,
#       "ranges": [{"start": 4475, "end": 4498}]}]}
#   0x117d loads i into eax, and eax is i until the increment at 0x1186 has run;
#   0x118a reloads it, so eax is i again from 0x118d to the end of the loop test.
```

**`--omit KEY[,KEY]...`** (repeatable, `decomp_all --json` and
`decompile --json`) leaves whole collections out of every record, for a caller
that wants the function's identity, `code` and `error` and not the rest. The keys
are `aliases`, `line_mappings`, `variables` and `types`; `variables` also withholds
`stack_objects`, which `--no-vars` already ties to it. `aliases` is for an entry
exported under many names: the record keeps its primary `name` and address, and
`unlace functions --json` (which takes no `--omit`) still lists every alias. An
omitted key is absent from every record, not emptied, and the document says which
ones in a top-level
`omitted` array, in record order. `variables: []` therefore still means a function
whose variables were examined and none reported, and an absent `stack_objects`
with no `omitted` still means none were recovered. A document that omits nothing
has no `omitted` key, so the default document is unchanged. The run-level
`language`, `count`, `error`, `assertions` and `warning_kinds` and each record's `name`,
`address`, `address_hex`, `object_location`, `size`, `code`, `error`,
`unstructured_gotos` and `warnings` (and `interior_to` and `declared`, where
they apply) are always present;
`code` and the exit status are what they are without the flag. An unknown key
exits 2.

```bash
unlace decompile ./fixture audit_many --json --omit aliases,line_mappings,variables,types
#   {"binary": "./fixture", "language": "c-language",
#    "omitted": ["aliases", "line_mappings", "variables", "types", "stack_objects"],
#    "count": 1, "error": null,
#    "functions": [{"name": "audit_many", ..., "code": "void audit_many(void) ...",
#                   "error": null, "unstructured_gotos": 0, "warnings": []}],
#    "assertions": [], "warning_kinds": {}}
```

Omitting a collection also skips the work behind it where nothing else needs it.
The line mappings and the variables' `line_numbers`/`addresses` come from a second,
markup render of each function, which runs unless both `line_mappings` and the
variables (`--omit variables` or `--no-vars`) are left out; `--omit variables`
skips the variable and stack-object extraction, as `--no-vars` does. For one
x86-64 function of 500 volatile stores, omitting `line_mappings`, `variables` and
`types` takes the document from 75,234 bytes to 22,603 (its C is 21,623). Over 24
decbench binaries (3,830 functions) the whole-binary document shrinks to 18% of its
default size, and a whole-binary run of `cmp` or `ln` takes 3-6% less time. For a
two-instruction function exported under 600 names of 177 bytes each, those three
leave 114,080 bytes, and adding `aliases` takes it to 836 (its C is 217).

**`--ctree`** (`decomp_all --json` and `decompile --json`) adds the **C syntax tree** of
each function's `code` to its record: statements and expressions as nested nodes, each with
its kind, its operands, its C type where the printer knows it, where its text is in `code`
and the instruction addresses it came from. It is opt-in because the tree is many times the
size of the code (coreutils `tr`, 185 functions, 135 KB of C: a 1.0 MB document without
it, 16.6 MB with it; the run time is the same within noise, 3.5 s).
The record gains two members after its last default one, `ctree` and `ctree_error`; every
other member, `code` included, and the exit status are what they are without the flag.
`--ctree` needs `--json`. With `--jobs N` each worker ships the tree in its result frame, so the
document is the same as with `--jobs 1`.

`ctree` is `{"language": "...", "style": {...}, "root": {...}}`, or `null` when the function has no tree;
`language` is the output language the tree was printed in (`c-language`, `rust-language`,
`go-language` or `java-language`, the `option setlanguage` names), and the tree prints in that
language's layout and forms;
`ctree_error` then says why (both are `null` on a record with no `code`). `root` is a
`function` node. Every node is an object, and a member a node has no value for is absent:

| Member | Meaning |
|---|---|
| `kind` | What the node is (the next table). |
| `children` | The nodes under it, in the order they print. |
| `text` | A leaf's spelling; a comment's, label's or prototype's text; a declaration's declarator; an operator's token; a call's opening token; the text of a `raw` node. |
| `op`, `form`, `close`, `spacing` | On an `op` node: the operator's name (`assign`, `add`, `lt`, `cast`, `deref`, `addr_of`, `subscript`, `member`, `ptr_member`, `cond`, `add_assign`, ...; absent for a token that has no name), how its token sits around its children (`binary`: between them, and with more than two children the node is a chain, `a + b + c`, which reads as C reads it, `(a + b) + c`; `prefix`: before the one child; `postsurround`: `a[b]`; `presurround`: `(type)a`; `space`: only its spacing between two children), its closing token (`]`, `)`, the `:` of `?:`) and the number of spaces on each side of the token. |
| `sep` | What separates the children of a `list` and the arguments of a `call`. |
| `grouped` | `true` on a chain whose text groups it from the left in parentheses, as the printer writes `&&` and `\|\|`: `((a && b) && c) && d` is one `and` node with four children. |
| `type` | The C type of the node's value, where the printer knows it: a variable's, a declaration's, a constant's (the type it was read with, when the printer printed it for a Varnode; a constant spelled from a value alone, such as a subscript index, has none), and the result of an operation (the type of the value the p-code op behind the node writes; a node that is only a part of what its op prints, and an operator `PrintC` writes outside its expression driver, has none). |
| `line`, `col`, `end_line`, `end_col` | Where the node's text is in `code`: 1-based lines, UTF-16 columns, end exclusive. |
| `addresses` | Instruction addresses in the target's address units, as in `line_mappings`. On an expression node: the instruction of the p-code op the node prints, and on a chain the instruction of each of its operators. On a statement: every instruction under it. |

| `kind` | Children | Notes |
|---|---|---|
| `function` | comments and blank lines above the prototype, the `prototype`, its `eol_comment`s, the body `block` | |
| `prototype` | the return `type`, the `func` name, one `decl` per parameter | `text` is the whole line |
| `decl` | its `type` tokens and its `var` | `text` is the declarator (`char *p`), `type` the declared type (`char *`) |
| `block` | the items between two braces | |
| `if` | the condition and the part it guards, the same two for each `else if`, then the else part if any; an `eol_comment` follows the condition or part it is behind | a part is a `block` or one statement without braces, a condition is an expression: that tells an `else if` from the else part. An `else if` chain is one node whatever its length |
| `while` | the condition, the body `block` | the condition `const` `true` prints `while( true )` |
| `do_while` | the body `block`, the condition | |
| `for` | the initializer, the condition, the step, the body `block` | an absent part is `empty` |
| `switch` | the value, a `block` of `case`, `default` and statements (Rust: of `arm`s) | with no block: `switch(value);`, a jump through a table with no recovered target |
| `arm` | the pattern (a `list` of its alternatives, `|` between them), the arm's `block` | a Rust `match` arm, `pattern => { ... }`; the wildcard `_` is `text` |
| `attribute` | | an attribute line above the prototype (Rust `#[...]`); `text` is the line |
| `case`, `default` | a `case`'s value | |
| `try` | the guarded `block`, the handler `block` | `text` is the handler's header (`catch (int)`) |
| `goto`, `label` | | `text` is the label |
| `break`, `continue` | | |
| `return` | the value, when it returns one | |
| `expr` | the expression | an expression statement; with no child, an empty statement `;` |
| `comment`, `eol_comment` | | a comment on a line of its own (at `style.comment_indent`), or behind the item before it |
| `blank_line` | | an empty line |
| `raw` | | text the kinds above do not cover, kept exactly as printed: as an item of a block its whole lines with their indentation, inside an expression that expression's text. Also what the text nests past the tree's last level (next paragraph) |
| `var`, `const`, `func`, `type`, `field` | | a variable, a constant as spelled, a function name, a type name, a field name |
| `text` | | any other atom, such as the name of a pseudo-operation (`ZEXT48`, `CONCAT44`) |
| `empty` | | nothing: an absent part |
| `paren` | one expression | its child in parentheses |
| `list` | expressions | separated by `sep`: the statements a condition runs before its test (`(a = f(), a != 0)`) |
| `call` | the callee, then the arguments | `text`, `sep` and `close` are `(`, `,` and `)` |
| `op` | its operands | see `op`, `form`, `close`, `spacing` above. An operator applied again to one of its own operands with no parentheses between is one node over all the operands, so `a + b + c + d` is one `add` with four children; so is one applied again to its first operand in parentheses (`grouped`). An assignment is never chained (`a = b = c` nests to the right), and `?:` has exactly three children |

A tree has at most **61 levels** (the `function` node is level 1, its body `block` 2, the
body's statements 3). What the text nests deeper stays text: an operand that would have
operands of its own on level 61 is a `raw` node, and a statement that has no room for its
block and operands is `raw` lines. Chains of one operator and `else if` chains are wide,
not deep, so only real nesting counts: 28 nested `if`s fit. A node of
level `d` is nested `3 + 2d` arrays and objects deep in the document and its `children`
and `addresses` one more, so the document nests at most 126, inside the default nesting
limit of the common JSON readers (`serde_json`: 128).

`style` holds what the print options and a language file decided and no node carries:
`indent` (spaces per level), `comment_indent` (the column of a comment line),
`brace_function`, `brace_ifelse`, `brace_loop`, `brace_switch` (`same_line`, `next_line` or
`skip_line`) and `keywords`, the statement keywords a language file respelled, by their C
spelling (`{}` without one; any of `break`, `case`, `continue`, `default`, `do`, `else`,
`for`, `goto`, `if`, `return`, `switch`, `true`, `while`). With a language file over C
(`--language-file`, "Language files") the nodes are the same and only spellings change: an
`if` node is still `"kind": "if"` and `style.keywords.if` holds its spelling, and an `op`
node keeps its `op` name with the respelled token in `text`.

The tree is the printed text as data: it has the operators, the folding, the parentheses
and the names the printer chose, and it prints back to `code` byte for byte. The exporter
checks that itself with the reference printer: every statement and every expression is
printed from its node and compared with the text it stands for, and a part that does not
print back exactly is kept as a `raw` node holding its text, so the document never states
a structure the text does not have. `cargo run -p unlace --example ctree_roundtrip` (the
reference printer, `unlace::unstable::printer::CPrinter`, over a `--json --ctree`
document) repeats the check from outside. Measured on 2026-11-26. For C, over the fixture binaries of this repository (1,482
binaries; 38,332 functions printed in C), every tree prints back to its `code` byte for byte;
38,327 hold no `raw` node and the other five hold nine between them, all of it text nested past
level 61. The C figure predates the other languages. Over the two parity corpora every printed
function exports a tree that prints back byte for byte, in each language. Without a `raw` node:
C 4,681 of 4,694 trees (the other 13 hold `raw` lines above the prototype: the type definitions
and helper preamble an option prints there); Go 196 of 201; Java 28 of 37; Rust 216 of 235. On
seven fixture binaries (46 functions each): Java 46 of 46, Rust 41 of 46, Go 43 of 46. The
`raw` nodes that remain are the text the typed vocabulary does not cover: Java's `try`,
`catch`, `finally` and `synchronized` statements; Rust's `if !(...)` conditions, raw-pointer
expressions and unstructured-goto `panic!` lines; Go's `for` loop temporaries and `fallthrough`.
`ctree_error` is one of:

- `the text was rewritten after it was printed (a cookie-literal return)`: the
  stack-cookie presentation pass edited the text.
- `pointer-argument casts were written into the text after the tree was built`: a
  whole-program run inserted a cast the tree could not follow (normally it does: the
  argument's node is wrapped in a `cast` node).
- `the tree does not print back to the text (first difference on line N)` or a token
  position error: the exporter's own check failed; the document reports that instead of
  a wrong tree.

```bash
unlace decompile ./sample sum_to --json --ctree
#   "code": "long sum_to(int n)\n{\n  long acc; ...\n  for (i = 1; i <= n; i = i + 1) {\n    acc += i;\n  }\n  return acc;\n}",
#   "ctree": {"style": {"indent": 2, "comment_indent": 20, "brace_function": "next_line", ..., "keywords": {}},
#     "root": {"kind": "function", "line": 1, "col": 0, "end_line": 11, "end_col": 1, "addresses": [4460, ...],
#       "children": [
#         {"kind": "prototype", "text": "long sum_to(int n)", ...},
#         {"kind": "block", "children": [
#           {"kind": "decl", "text": "long acc", "type": "long", ...},
#           {"kind": "eol_comment", "text": "// stack - 0x10", ...}, ...,
#           {"kind": "for", "line": 7, "col": 2, "end_line": 9, "end_col": 3, "addresses": [4468, 4480, 4482, 4486, 4496],
#             "children": [
#               {"kind": "op", "op": "assign", "form": "binary", "text": "=", "spacing": 1, "type": "int", ...},
#               {"kind": "op", "op": "le", "form": "binary", "text": "<=", "spacing": 1, "type": "bool",
#                "line": 7, "col": 14, "end_line": 7, "end_col": 20, "addresses": [4496],
#                "children": [{"kind": "var", "text": "i", "type": "int", ...}, {"kind": "var", "text": "n", "type": "int", ...}]},
#               {"kind": "op", "op": "assign", ...},
#               {"kind": "block", "children": [{"kind": "expr", "children": [{"kind": "op", "op": "add_assign", ...}]}]}]},
#           {"kind": "return", "children": [{"kind": "var", "text": "acc", "type": "long", ...}]}]}]}},
#   "ctree_error": null
```

`types` is the layout side of the same record: one object per composite, enum or
typedef the function's C names, carrying its name, its definition text (the same
line(s) the printer gives it) and its size. It is present
unless `--omit types` and is empty unless `--option structdefs on` — the array and the
definitions that option prints above the function are one decision. `size` is
the size the type is held at, which an opaque shell has too (a `libctypes`
`FILE` reports 216 with no member known), so "layout unknown" is read off the
`/* opaque */` `definition`, never off `size`.

The run-level verdict is aggregate, not fail-fast. If the selected set is non-empty
and every record has `code: null`, `decomp_all` first emits the complete JSON or
text result, then reports `decompilation produced zero function bodies ...` on stderr
and exits `1`; JSON also carries that message in its top-level `error`. If even one
record has a body, the run remains exit `0` with top-level `error: null`, and every
failed function stays visible in its own record. An empty narrowed selection remains
the filter answer described above rather than an all-failed run.

Behaviors specific to `decomp_all`:

- **Executable default targets** — an unfiltered run decompiles canonical entries
  contained by loader sections marked `CODE`, minus the **import pointer slots**
  the loader resolved names at. Callable slots in PE IATs, Mach-O symbol-pointer
  sections, and similar data areas remain in `unlace functions`, remain installed
  for named calls and prototypes, and remain reachable through explicit `--addr`;
  they are not automatically decoded as function bodies. A Mach-O slot whose
  import's mangling names a data object (a Swift type's metadata or descriptor, a
  witness table, an Objective-C class, a C++ vtable or static member) is not in
  `unlace functions` at all: it is named in the symbol table only, as an ELF GOT
  data slot is, and that name selects the slot as a data object (`unlace xrefs
  --to OBJC_CLASS_$_NSObject`, `unlace read`). The slot test is what
  covers a packed PE that keeps its whole import directory inside its one
  `CODE|EXECUTE` section, where the section flags cannot tell the two apart.
  Analysis-discovered entries inside executable sections join
  this default set, and so does a PE entry point declared inside the image's own
  header page — the `SizeOfHeaders` bytes before the first section, where a
  packer is free to lay its stub and where no section flag speaks for the bytes
  at all. Nothing else in a header page is decompiled; an entry in a section the
  image flags non-executable still needs the `--define-function` above. A name that identifies entries at several addresses is rejected as
  ambiguous instead of selecting the first. Loaders without section metadata retain the
  complete inventory. A `--define-function` declaration outranks both tests, so an
  address the import directory claims can still be decompiled on request.

- **Relocatable-object selectors** — an `ET_REL`/`.obj` is loaded into a synthetic VMA
  space, but its original coordinates remain available. `--addr` accepts a synthetic
  `0xVMA`, `.section+0xOFFSET`, or `SECTION_INDEX:0xOFFSET`. A bare numeric address keeps
  backward compatibility: a mapped synthetic VMA wins; otherwise it resolves a defined
  function at that raw section offset only when unique. Ambiguities list every candidate
  with its section, raw offset, synthetic VMA, and symbol binding. Arbitrary unmapped
  addresses are errors. Only symbols marked undefined/import by the object are reported as
  external.

- **An ambiguity offers a selector the input actually has.** Section-qualified coordinates
  exist only in a relocatable object, so a linked image whose name identifies two entries
  is offered the address form instead, one per candidate — and its candidates are reported
  at the addresses the image is mapped at, not as synthetic VMAs:

  ```bash
  unlace decompile ./mre _decode
  #   error: selector "_decode" is ambiguous; candidates:
  #     _decode at 0x10000039c
  #     _decode at 0x1000003e0
  #   use an address selector to choose one candidate: --addr 0x10000039c, --addr 0x1000003e0
  ```

- **Relocation diagnostics** — supported relocations are applied before decoding. Entries
  that cannot be applied are grouped by architecture, relocation type, and failure reason,
  with exact totals, at most eight groups, and at most three samples per group. A public load
  emits that report at most once; successful loads are silent. Diagnostics remain on stderr,
  so JSON on stdout stays valid, and the fixed group/sample limits keep stderr bounded even
  for objects containing thousands of identical failures.

- **One record per function entry** — a whole-binary run reports (and decompiles) each
  entry address exactly once. A function can carry several names: a `.symtab` symbol
  plus a debug-info one (`macho_dwarf.o` has `_l0` and `first_byte` at `0x0`), a
  decorated/undecorated PE pair, or the generated `sub_<addr>` placeholder an analysis
  pass registers over an already-named entry. An ELF image can also give one address
  several symbol-table names — a weak alias beside its strong symbol (`fflush` beside
  `_IO_fflush` in static glibc), a versioned or compatibility spelling, a veneer or
  `.localalias` beside the global it shares a body with. The first of those in
  `.symtab`, PLT, `.dynsym` order is the loader's name for the address, the one call
  sites print; the others are only ever `aliases`. The exception is gcc's `.localalias`: a local alias of a recursive weak function lists first but shares its body with the global name, so it is an alias whenever another name holds its address. `name` reports the most informative of
  them — a real symbol beats a synthesized `_INIT_<i>`/`_FINI_<i>`/`_DT_INIT`/`_DT_FINI`
  table name, which beats a generated `sub_`/`func_`/`FUN_`/`LAB_` placeholder; ties
  prefer the unprefixed spelling (`main` over `_main`), then the shorter name — and
  `aliases` carries the rest (`[]` when there is only one). `--functions <name>` matches
  aliases too, so any name that used to select a function still does: an ELF alias
  spelled like a different function's own name never takes that name over, except from
  an import stub (a definition wins over a same-named PLT stub). On ARM the Thumb
  mode bit is folded out of symbol addresses, so a function whose ELF `st_value` is odd
  (`compute` at `0x100b9`) is reported once, at its real even entry — and `--addr` accepts
  either spelling, resolving an odd ARM address to the entry it belongs to instead of
  decompiling mid-instruction. The fold is ARM-only: an odd address on a byte-aligned ISA
  is a genuine entry and is left alone.

- **Injected default options**: under the concrete `reliable` preset it injects
  `option listing on` unless the caller names
  `listing` (DIV-15), so the default-on `noreturn_propagate` call-graph fixpoint fires and
  a stripped binary's unnamed exit/fatal wrappers no longer swallow the functions after
  them; on non-x86-64 binaries it likewise injects `funcstart_patterns on` and `aif on`
  unless the caller names them (see `docs/history.md`). `--option listing off` opts
  out. Single-function `unlace decompile` injects the Listing the same way, and
  reaches for the **discovery half on a second attempt**: a by-name selection that
  the console answers with `no function matches` is retried once with
  `funcstart_patterns on` + `aif on` on a non-x86-64 image, so a name that exists
  only because discovery generated it -- the `sub_<addr>` `unlace functions` and
  `unlace strings` print -- selects the same entry those surfaces report. Nothing
  that already resolved changes: the first attempt is the script it has always
  been, and the retry is skipped for `--addr`, for an ambiguous selector, and for
  a load or pipeline failure. The bundle is not injected up front because it
  changes the entry set and not every entry it adds is real -- on i386 and PPC64
  the prologue matcher seeds a start a few bytes inside a function it already
  knew (PPC64 ELFv2's local entry point), and `funcboundflow` then truncates the
  outer function at that seed. That trade is the whole-binary surfaces' to make,
  where the wider inventory is the point; a single-function request that already
  named its function gains nothing from it. (The gap was invisible under the
  default `auto` policy below 500 KiB, which resolves to `aggressive` and names
  all three options itself.) The injected `aif on` is the byte-granular gap
  cursor; `aggressive` sets `aif strict`, the aligned one, and an explicit
  `--option aif on` after it replaces `strict` by last-write precedence.
  `unlace functions` shares the **discovery** half of that policy (DIV-68): on a
  non-x86-64 binary it injects `funcstart_patterns on`, `aif on`, and the
  `listing on` those two are gated behind, so the inventory always contains every
  entry `decomp_all` would decompile (stripped betaflight STM32F405 under
  `--mode reliable`: 1 entry listed before, 5,798 after, against the 5,797
  `decomp_all` decompiles). That costs a whole-program decode there — 0.08 s to
  5.27 s on that firmware — which is the price of a correct answer. On x86-64
  `unlace functions` injects nothing and is unchanged: the Listing is measured
  entry-neutral on that architecture, so it stays the decompiling surfaces'
  default. The interactive console keeps the engine default off; an auto-selected
  `aggressive` preset names all three itself, on either surface.
  Omitted `--mode` first resolves the size-based `auto` policy. `--mode fast`
  names and disables the three exhaustive program-wide decode/discovery options
  (`listing`, `funcstart_patterns`, `aif`), suppressing those injections, and
  enables `fast_funcdisc`. That bounded pass recursively promotes direct CALL
  targets from loader-backed roots and adds conservatively validated
  pointer-table targets, so a stripped project does not collapse to imports plus
  its entry point. An explicit `--addr` selector suppresses the preset-provided
  pass because the entry is already known; `--functions` keeps discovery active
  so generated names can resolve. Explicitly spelling `--option fast_funcdisc
  on` opts an address run back in. A later explicit `--option` always wins.
- **Per-function watchdog** — `--max-fn-seconds N` (`0` disables): an
  unfiltered `decomp_all` run in the resolved `fast`
  preset defaults to 10 seconds per function. On native, selected-function runs
  and the other presets retain 120 seconds; an explicit value always wins. WASM
  arms only the fast whole-binary 10-second policy and leaves its other commands
  unbudgeted. `unlace decompile` takes the same flag (default 120). A function
  whose decompile drive exceeds the budget is cut off cooperatively (deadline
  probes at the action/rule-pool/heritage loop boundaries, including each range
  heritage guards, each region-structuring round, and before, between and after
  the models of each flow-time jump-table recovery) and recorded as that
  function's `error`
  (`"per-function decompile budget exceeded (N s) in <pass>"`), the batch
  continuing. `<pass>` is the first probe that saw the deadline pass, the
  innermost loop that was running: an action (a rule pool adds its busiest rule
  this function, or `rules a and b keep changing one op` for two rules that undo
  each other), `heritage`, `region structuring`, or a jump-table step, and
  anything inside a flow-time table recovery adds `during jump-table recovery at
  <indirect-jump address>`, e.g. `in action oppool1 (busiest rule earlyremoval)`
  or `in jump-table recovery at 0x1820e009b`. Printing the function and
  extracting its variables get what the drive left of the budget; a render
  that runs past it fails the same way, `in rendering C` or `in extracting
  variables`. This is not a hard process timer: it does not bound
  discovery, unprobed decoder work, artifact
  construction, total export time, or memory. Driver policy, not a stage-model
  settable — zero output change for a function whose drive and render complete
  before expiry; the console / `decomp_dbg` parity path arms it only when given
  `decomp_dbg --max-fn-seconds N`, which `unlace decompile` passes. On `unlace
  decompile` the budget covers the flow follow `load` made as well as the
  drive, as it does on `decomp_all`, whenever the drive adopts that follow
  (no function-scoped `--assert`/`--kassert` directive or `formatstring full`),
  and a stopped function's shell is printed without following its flow again;
  `--raw` and `--regions` follow it after the shell, unbudgeted.

- **Per-function memory limit** — `--max-fn-memory MiB` (`0` disables) on
  `decomp_all`, `decompile-graph` and `unlace decompile`.
  A function is stopped once the process decompiling it holds more than MiB
  resident AND the function itself has added at least 64 MiB since it began;
  it is cut off at the same cooperative probes as the watchdog and recorded as
  its `error` (`"per-function memory limit exceeded (N MiB)"`), and the batch
  continues. The 64 MiB floor is what keeps a long batch's creep (the
  per-image facts later functions read) from stopping an ordinary function,
  so the process can end up to that much over the limit before a function is
  blamed. The resident set is read when each function starts and then at most
  every 50 ms while it runs. Before a function starts, a process holding
  16 MiB more than the last release left first hands free heap pages back to
  the system (glibc `malloc_trim`) and measures again, so a function is not
  charged for the freed working memory of the large function before it; a
  stopped function hands its own back before the next one starts. With no
  explicit limit the same release happens once the process holds 64 MiB more,
  at most a thirty-second of the run's time. These releases happen only on
  Linux with glibc; on Windows and macOS what the allocator keeps is its own
  policy, and a function starts from the resident set it left. A one-worker
  run in the callee-first order (option `protoorder`, the whole-binary
  default) keeps each finished result in an anonymous temporary file in the
  system temporary directory (`TMPDIR`, `%TEMP%` on Windows) until its last
  round, as a `--jobs` worker hands its results over, and lets the call graph
  it planned that order with go before the first function, so neither the
  results of the functions before one nor the graph is charged to it. The
  file has no name and goes when the process ends, however it ends; results
  that cannot be written to it stay in memory. The `--json` document is
  written a record at a time, so it is not held whole beside the results.

  An explicit limit is per process: the serial run, each `--jobs N` worker,
  and the `decomp_dbg` child of `unlace decompile` each get the value given.
  When the flag is absent and the process runs under a finite cgroup v2
  `memory.max` (`docker run --memory`, `systemd-run -p MemoryMax=6G`), every
  one of those processes takes the **cgroup default** instead, which budgets
  the container rather than the process. Its margin is max(512 MiB, 10% of
  the cap): a function that has itself grown by the margin is stopped once a
  capped cgroup on the path to the root holds more than its cap less the
  margin (5,529 MiB of a 6 GiB cap, after 614 MiB of growth), counting
  `memory.current` without the file-backed pages reclaim can drop
  (`active_file` + `inactive_file`). Under a small cap the growth needed is
  half the room the cap left the process when the function started, if that
  is less (and never under 64 MiB), so a runaway is stopped before the cap
  is reached. Every `--jobs` worker therefore shares the one budget, and a
  worker whose function is taking the container to its cap records that
  function's memory `error` instead of being killed. A function that grew by
  less is never stopped, nor is one that grows while the container has room.
  Inside the margin band the stop is a judgment, not a measurement: a
  function that grew by the margin while other workers filled the container
  can be stopped although it would have fit, which of them it is varies from
  run to run, and each such stop usually stands in for a worker the kernel
  would have killed. The cgroup is read only on a 50 ms sample that finds
  the function grown that much, and free heap pages go back as with no
  explicit limit. The error names the limit,
  as for an explicit value. A pool wider than the container can hold even
  without its big functions (each worker's load counts) can still be
  killed; `--jobs N` lowers it. An explicit
  value, `0` included, always wins; outside a capped cgroup there is no
  default, and a function the limit never stops is unchanged. It reads the
  resident set (`VmRSS` on Linux; on Windows the larger of the working set and
  the private commit), so on a platform without one (macOS) a non-zero value
  is refused. A function the limit stops usually has an
  alternative that keeps some output: `--max-size N` leaves functions over N
  bytes out of the run, and `--option maxinstruction N` truncates their flow
  (see *The instruction budget*).

- **`--jobs N|auto` — the worker pool, and the decode lanes.** The per-function
  loop is ~96% of a whole-binary run's wall clock and the engine is
  single-threaded, so `--jobs N` spreads it over `N` copies of the `unlace` binary.
  `--jobs 1` is the default and is today's in-process path, byte for byte. Also
  on `decompile-graph`; `--jobs-chunk N` fixes the
  functions per scheduling unit and `--jobs-full-load` makes each worker run its
  own whole-binary discovery instead of taking the parent's inventory.

  The same flag also sizes the **discovery decode**, which is the other half of a
  big run's wall clock and happens before any worker is spawned — so `--jobs` is
  accepted by `unlace functions` too, which never spawns a pool at all. That half
  has its own section below.
  - **The output of a run does not depend on how the pool scheduled
    it.** Work is handed out in a longest-first order that is deliberately not
    output order, but every target owns a slot and results are merged
    positionally, so the document is identical to `--jobs 1`, synthesized
    structures included (below), whatever order the workers finish in. On
    `decomp_all` that holds with `--option
    protoorder off` on both runs: a worker cannot see another worker's callees,
    so the pool does not take the callee-first order (the next bullets). The
    concrete `--mode`, every resolved `--option` and the watchdog budget are
    settled once by the parent and passed to every worker.
  - **It is the serial answer with `--option protoorder off`.** A serial
    `decomp_all` decompiles callees first by default
    and types call arguments from what each callee recovered; a pool worker
    cannot see another worker's callees, so the pool does not. The same batch
    decides which globals and tables are arrays (`elemptr`): a global is
    declared an element pointer only where every function that uses it agrees,
    which no worker sees, so a pool of more than one function types no global
    or table, and neither does a serial run that is not callee-first. Under
    `--jobs N` with the default, the parent prints a note and call-argument
    types and array globals can differ from the serial run; add `--option
    protoorder off` to both to compare them byte for byte.
  - **It can depend on how the work was divided, wherever the engine's own output
    already does.** A few emission decisions are first-toucher-wins in the
    per-process type and symbol database, so they are a function of which *other*
    functions the same process decompiled, and sharding changes that set. On the
    18 MB PE above this is 2 of 32,777 functions, both a two-byte string constant
    rendering as `"BM"` where the serial run printed the UTF-16 `"䵂"`. The pool
    does not cause it: a serial `--filter '^sub_18073e690$'` over the same load
    prints `"BM"` too, and adding the function that reaches that address first
    turns it back into `"䵂"`. `--jobs 1` is the definition of the answer.
  - **Synthesized structures keep their serial names.** `structsynth` names a
    `struct_N` in decompile order, each function reading what the ones before it
    minted, so a worker left to itself would number its own. Instead the workers
    record every question a function asks the structure ledger and what their
    own ledger answered, and the parent replays the questions in target order to
    get the answers the serial run gets. A function whose own structures have
    exactly the members of the serial ones keeps its text with the numbers
    renamed; the others are decompiled a second time, by the same workers, with
    the serial answers. The run says so on stderr:

    ```text
    [unlace --jobs] structsynth: 106 function(s) with synthesized structures named as --jobs 1 --option protoorder off names them: 100 renamed, 10 decompile(s) again
    ```

    The line names the serial run it replayed: on `decomp_all` that is the
    one without the callee-first order, and on
    `decompile-graph`, which never takes that order, plain `--jobs 1`.

    The second decompile's questions are checked against the first (a question
    asked twice counts once). A function whose answers change what it asks next
    has its questions corrected and the replay runs again, which renames or
    decompiles only what moved. The functions with structures are decompiled
    once more in order by a single worker, with a `note:` line saying why, when
    that does not settle, when a structure has a field type another worker may
    not hold (`PEB`/`TEB`, which `pebnames` creates only in a worker that reads
    them), or when a second decompile fails where the first did not.
  - **Memory, not cores, is the limit.** Every worker loads the binary itself, so
    peak memory is roughly `N ×` one worker's resident size, on top of the
    parent's. On an 18 MB PE with 33,214 functions that is 469 MB per worker
    against the parent's 1.99 GB, because a worker skips the discovery the parent
    hands over; `--jobs-full-load` puts each worker back on the parent's own load
    and its memory. `--jobs auto` takes this machine's parallelism capped at 16,
    then lowers that to what free memory holds and says so; an explicit
    `--jobs N` is obeyed with a warning instead. The pool takes two thirds of
    the free memory, at a quarter of the parent's peak resident set per worker
    (256 MiB at least; the whole peak with `--jobs-full-load`). Free memory is
    Linux `MemAvailable`, or, under a cgroup v2 `memory.max` (`docker run
    --memory`, `systemd-run -p MemoryMax=`), what that cap still leaves when
    it is the tighter bound: for each capped cgroup
    on the path to the root, its `memory.max` less its `memory.current`
    without the file-backed LRU pages (`active_file` + `inactive_file`) that
    reclaim can drop. The message then says `free under a cgroup's
    memory.max`. On Windows it is the smaller of the free physical memory and
    the commit still available, since Windows refuses an allocation past its
    commit limit (the worker then aborts with `0xc0000409`), and a worker's
    cost is priced from the larger of the parent's peak working set and its
    peak commit. On macOS it is `hw.memsize` times `kern.memorystatus_level`,
    priced from `ru_maxrss`. A cgroup v1 limit is not read (only
    `MemAvailable` applies); on other platforms `auto` is the core count,
    untrimmed.
  - **Small runs are slower.** A worker pays a whole program load before its first
    function (17 s on that PE), so a run only wins once the work exceeds one such
    load — a few hundred functions there, and nothing at all on a handful of
    them.
  - **The first progress lines omit ETA.** The pool waits until every worker has
    completed its first chunk, then estimates from work completed after that
    point. Worker startup is therefore shown in elapsed time but is not projected
    across the remaining functions.
  - **The watchdog becomes a real one.** `--max-fn-seconds` is cooperative in
    process, so a function wedged where nothing polls the deadline runs through
    it; the parent, which is not the stuck process, kills a worker that has
    produced no record for well past the budget and records the function it was
    running as `error`. The same budget is a wall clock, so a function that
    finished just inside it serially can miss it under N-way contention: the run
    reports how many did and points at `--max-fn-seconds`.
  - **A worker that dies costs one function, not its chunk.** A worker
    decompiles its chunk in order and writes each result as it finishes, so when
    it dies — a panic, an OOM kill, a signal, the stall watchdog — the pool knows
    which function it was on and which never started. The one ordered
    structsynth worker holds its results until its sweep has run. It writes a
    marker as it starts each function instead, so the stall watchdog times each
    of its functions and not the whole chunk, and a stall there is charged to the
    function that stalled. The thread that gave it
    the chunk re-runs every function the worker did not deliver, one function per
    chunk: the one that was running first, on a fresh worker, so its `error`
    record is the failure it repeats on its own, then the rest. Without this, one
    panicking function took its whole chunk with it (26 to 512 functions wide on
    a large binary). A worker that died in its own program load, before its
    first function, is no exception: the parent has already loaded the same
    binary, and what kills a worker there is the machine — every worker loads at
    once, and an allocation refused then aborts it (`exit code: 0xc0000409` on
    Windows, `signal: 6 (SIGABRT)` elsewhere) — so its chunk is re-run like any
    other. Two failures are not re-run: a function the stall watchdog killed (it
    already ran four times past its budget, and a second try costs the same
    window again); and a chunk no worker ran at all, because a spawn was refused
    or its spec could not be written.

    The cost is one extra worker load for every function that fails again on
    its own, because its crash takes the re-run's worker with it; functions that
    succeed share one worker. Chunks are cut from functions sorted by size, and
    functions that crash alike tend to sit next to each other, so the functions
    that never started are re-run in an order spread across the chunk rather
    than one neighbour after another. A re-run is never re-run. A function
    that stalls when re-run costs one stall window and the chunk carries on, as
    a stall in a planned chunk costs one function. A chunk stops re-running at
    the first re-run that cannot start (no worker spawns, or the new one dies in
    its load), once two of its re-runs have stalled, so one chunk waits out at
    most two extra stall windows, and once 8 of its re-runs (not counting the
    function that was running) have failed again and they outnumber the ones
    that came back. And no re-run starts while 16 or more re-runs have failed
    or could not start and they outnumber every result the workers delivered,
    which is what workers that die on everything look like; the run says so
    once, and re-running
    resumes when deliveries catch up, so a burst of crashes among the large
    functions a run starts with does not switch it off. Functions left behind
    keep their `error`, with `; not re-run: <why>` appended. The closing lines
    count both sides:

    ```
    [unlace --jobs] 18 function(s) left unfinished by a failed worker process were re-run one at a time and recovered.
    [unlace --jobs] warning: 1 function(s) have no result because their worker process failed (crash, OOM kill, an external signal, or the stall watchdog); they are `error` records in the output. 1 of them failed again when re-run on their own. Re-run those functions, with fewer --jobs if the machine ran out of memory.
    ```

    A run where no worker dies is unchanged, byte for byte and in time. Re-runs
    happen on the thread that owned the chunk, which was that chunk's serial
    path anyway, so crashes cost worker loads, not parallelism.
  - **Cancelling the run stops the pool.** Each worker's stdin is a pipe whose
    only write end its parent holds; end-of-pipe means the parent is gone by any
    route including SIGKILL, and the worker deletes the shared scratch directory
    (0700, holding the symbol inventory and every function's C) and exits.
  - `--assert` and `--raw-image` are refused with `--jobs > 1` **on the pool
    surfaces**: assertion outcomes are per-load state a pool cannot merge, and a
    raw image's entry seeds are its load. `unlace functions --jobs N` spawns no
    pool, so both combinations work there — the lanes read the parent's own
    overlaid bytes, and a raw image simply runs no discovery walk.

The decbench backend (`decbench/decompilers/raw/unlace_raw.py`) shells out to
`unlace decomp_all --json`.

### `--jobs N` — the decode lanes

The decode lanes are the half of `--jobs` that is **not** the worker pool, so they
apply to `unlace functions` — which never spawns a pool — exactly as they do to
`decomp_all` and `decompile-graph`.

- **`--jobs N` runs the discovery walk on N decode lanes.** The
  recursive-descent walk that finds and disassembles every function is the
  dominant cost of loading a large image (71 s of an 80 s load on a 147 MB
  x86-64 binary). Under `--jobs N` it runs on N threads inside the one process:
  the seed list is cut into `32 × N` address intervals, each lane decodes only
  the addresses it owns, and a successor outside its interval is handed to the
  interval that owns it. Nothing is shared but the image bytes, each lane has
  its own SLEIGH engine, and the result is the serial walk's, byte for byte —
  the same inventory, the same disassembly, the same references. Measured on
  that binary: `unlace functions --json` 76.6 s serial against 18.6 s at
  `--jobs 16` (4.11x), identical stdout.
- **Where the lanes will not run.** All-or-nothing, decided once before any
  thread, with the serial walk — which is byte-identical by definition — as the
  fallback. With `--jobs > 1` the walk says which it took:

  ```text
  [unlace --jobs] decode: 16 lanes, 512 intervals
  [unlace --jobs] decode: serial (language commits context)
  ```

  A gate refusal prints one line. A refusal *after* the lanes start prints two —
  the plan line, then `decode: serial (<reason>)` — because the plan line is
  printed before the walk and is not withdrawn. `UNLACE_DECODE_STATS=1` adds a
  third.

  The gate group, decided before any thread is spawned, so nothing is wasted:
  `language commits context` (the loaded `.sla` has a `globalset`, so a decode at one address
  changes how another decodes — ARM, MIPS, PowerPC, PA-RISC, PIC, 16-bit x86 and
  friends, while 32-bit x86, x86-64, AARCH64, RISC-V, SPARC, SuperH and Z80 pass),
  `language has
  delay slots`, `no rebuildable decode engine`, `loader cannot share its bytes`,
  `per-address decode context`, `executable range not fully mapped`, `executable
  image too small` (under 8 MiB of executable bytes the engine builds cost more
  than they save), `no seeds`, `no threads on this target`, `engine rebuild
  failed` and `rebuilt engine disagrees` (the pre-spawn probe re-decodes 1,024
  sampled seeds on a rebuilt engine and compares them against the parent's).
  `thread spawn failed` sits between the two groups: the OS refused a lane
  thread (`RLIMIT_NPROC`, a container `pids.max`, no memory for a stack), and
  whether anything is discarded depends on which spawn failed — the first one
  discards nothing. After the lanes start, `lane fault`, `unmapped fetch`,
  `merge collision`, `round limit` and `context moved` each discard the parallel
  result and re-walk serially. `unlace functions --raw-image` reports
  `a raw image's discovery walk has no lanes`: `rawdiscover` is a serial sweep
  and descent, so the flag has nothing to size. Nothing is printed when `--jobs` is
  absent and `UNLACE_DECODE_JOBS` is unset.
- **The two caps are different numbers.** `--jobs auto` gives the pool this
  machine's parallelism capped at 16 (a worker pays a whole program load) and
  the decode lanes the same parallelism capped at 32 (a lane pays one SLEIGH
  engine, ~48 MB); `auto` is then trimmed further by the free-memory estimate.
  An explicit `--jobs N` is obeyed as written for the pool — warned about when
  it does not fit, never lowered — and capped at 32 for the lanes.
- **The lanes neither shrink the pool nor grow it.** They raise the parent's
  peak resident size while they run (5.74 GiB serial against 8.67 GiB at 16
  lanes and 9.55 GiB at 32, on that binary), and the pool sizes itself from that
  peak — so the parent subtracts what its own lanes added before estimating a
  worker, which is forced back to one lane and never pays it. Without the
  subtraction `decomp_all --jobs auto` prices a worker ~1.5x too high and
  opens a pool ~40% smaller than the serial run's. The subtraction is **bounded
  by the lanes' own footprint** — one rebuilt engine per lane plus the shards
  the merge is still holding — because the rest of it is inferred from a
  per-instruction map price measured on the `listing off` walk, and a `listing
  on` walk's map costs over twice that. Unbounded, the surplus would read as
  lane cost and price a worker ~2x too *low*, which is an OOM kill rather than a
  narrow pool.
- **`unlace xrefs` and `unlace strings` are out of scope.** They run a different,
  order-dependent walk of their own, which this does not touch.
- **Comparing runs.** On a decompiling surface pass `--max-fn-seconds 0` to both
  sides of an A/B, or a function that finishes just inside the budget on one
  side and misses it on the other will move the document for reasons that have
  nothing to do with the lanes.

## `unlace slice` — the program slice of one value at one point

`unlace slice <binary> <func> <0xaddr> <[space:]offset:size> [--forward] [decompile options]`
decompiles the function, then asks the console for the backward slice (default) or the forward slice
(`--forward`) of one value at the point `0xaddr`. The value is named by its offset and size in its
address space (`ram:0x10:8`, or `0x10:8` for any space). The slice is over the decompiled SSA def-use
graph and reports the ops and values it reaches on stderr as `[unlace slice]` lines. The C output is
printed exactly as `unlace decompile` prints it, so the subcommand does not change decompile output.
The point must be an op that reads or defines the value; otherwise the command reports no matching
varnode.

## `unlace map` — which instructions a span came from, and what an address printed

```bash
unlace map ./a.out main --line 12                 # the instructions line 12 came from
unlace map ./a.out main --span 12:5-14:20         # the same for a span of the text
unlace map ./a.out main --addr 0x401020           # the text that instruction printed,
                                                  # and the variables live there
unlace map ./a.out 0x401000 --addr 0x401020 --json
```

One function is decompiled over its own load, exactly as `unlace decompile <binary>
<func> --json --tokens --storage` decompiles it, and one question about its output
is answered from that record (`crates/unlace-cli/src/map.rs`). The function is a
name, or an address when it starts with `0x`, as for `unlace decompile`. Exactly one
of the three queries is given:

- `--line N`: the addresses of the instructions that line `N` of the code came from,
  one `0x` address per line, ascending. Lines count from 1.
- `--span L1:C1-L2:C2`: the same for the text from line `L1` column `C1` up to, not
  including, line `L2` column `C2`. Columns count from 0 in UTF-16 code units, the
  coordinates of the token map, so a token's span is `line:col-line:(col+len)`. The
  answer is the instructions of every token the span touches; `--line N` is
  `--span N:0-(N+1):0`.
- `--addr 0xADDR`: the runs of text that came from the instruction at `ADDR`, one
  `span L:C-L:C<TAB>text` line per run (tokens of that instruction next to each other
  on one line are one run), then the variables live on entry to that instruction, one
  `var NAME<TAB>TYPE<TAB>storage` line each. The storage is the pieces of the
  variable's `storage` whose ranges hold the address, as `eax(4)`, `stack-0x14(4)`
  or `ram:0x4010(8)`: the place and its size in bytes. A parameter and the frame slot
  it is spilled to answer as one variable. An address that no token names prints no
  span, which is the answer for an instruction whose effect the C shows nowhere (a
  `push`, a register move that was folded away); its live variables are still
  listed. An address outside the function prints nothing.

The lines and columns index the text of this decompile, so give `map` the flags the
text was made with: `--language`, `--language-file`, `--mode`, `--option NAME VALUE`,
`--rules`, `--define-function`, `--assert` (and `--assert-strict`), `--project`,
`--types`, `--types-cpp`, `--isa`, `--slice`, `--target`, `--sleighpath`,
`--raw-image --base`, `--max-fn-seconds` and `--max-fn-memory` mean what they mean on
`unlace decompile`, and so do `--image`, `--follow-images` and `--member`. A
whole-binary `decomp_all` can print a function
differently from the one-function decompile `map` runs (the pointer-argument casts,
callee-first prototypes); ask about the text `unlace decompile` prints, or read the
`code` of the `--json` answer.

```bash
unlace decompile ./sample.elf sum_to | cat -n
#      7	  for (i = 1; i <= n; i = i + 1) {
#      8	    acc += i;
unlace map ./sample.elf sum_to --line 8
#   0x1180
#   0x1182
unlace map ./sample.elf sum_to --addr 0x1182
#   span 8:4-8:10	acc +=
#   var n	int	edi(4), stack-0x1c(4)
#   var i	int	eax(4), stack-0x14(4)
#   var acc	long	stack-0x10(8)
```

`--json` prints one document instead:
`{binary,function:{name,address,address_hex},query,code,error}` plus the answer.
`query` repeats the question as `{start:{line,col},end:{line,col}}` or
`{address,address_hex}`; `code` is the text the places index. A `--line` or `--span`
answer adds `addresses` and `addresses_hex`; an `--addr` answer adds
`spans: [{start:{line,col},end:{line,col},text}]` and
`variables: [{name,type,kind,storage:[{space,register,offset,size}]}]`, the rows and
pieces of *The JSON documents* above without their ranges. `error` is `null` on
success. A function that does not exist, one that fails to decompile, and one whose
token map does not rebuild its code (`tokens_error`) exit 1 with the reason on
stderr and, under `--json`, in `error`, with `function` and `code` `null` when there
is no function to name. A missing or doubled query and a malformed span exit 2.

## `unlace xrefs` — cross-references

```bash
unlace xrefs ./a.out --to authenticate            # who references this?
unlace xrefs ./a.out --to 0x1030 --json           # by address, machine-readable
unlace xrefs ./a.out --from main                  # what does this reference?
unlace xrefs ./a.out --from main --kind call      # call sites only
```

The navigation query: `--to` returns everything that references the target — call
sites, branches, and data references — and `--from` returns what the target
references: its callees, the functions it tail-jumps to, and the data it touches.
The two directions and the per-row `kind` mirror the DecLib CLI's
`xref_to`/`xref_from`, so an agent that knows one knows this.

The target is a **symbol name or an address** (`0x`-prefixed, or bare hex). A name
is always resolved as a symbol first, so a function really called `abc` is not
silently read as `0xabc`. Function names, the `s_<addr>` string symbols the
`strings` pass installs, and named data globals all resolve — which is what makes
the string-to-its-users hop work: `unlace xrefs ./a.out --to s_400915`. A function
name that identifies several *distinct* entries — two same-named locals in a
relocatable object — is reported as ambiguous with every candidate, never answered
for whichever one the symbol table holds first. A name that identifies several
addresses of the **same** callable is not ambiguous in any sense the caller can
act on and is answered; see below.

| `kind` | What it is |
|---|---|
| `call` | A CALL to the target (a call site): a direct `CALL 0x1030`, or a `CALL qword ptr [slot]` that reads its destination out of a fixed slot — the shape every imported Windows API call has. The slot is where the edge lands, because the slot is what carries the import's name. Also a call through a register an earlier instruction loaded from such a slot — `adrp x16,_malloc@GOTPAGE; ldr x16,[x16,…]; blr x16`, `mov rax,[rip+slot]; call rax` — filed from the call; the load is its own `read` row of the slot. |
| `jump` | A direct branch to it: a tail call, a PLT thunk. Intra-function branches are control flow, not references, and are omitted from `--from`. |
| `data` | The target's address is materialized as a value — address-taken: a function pointer, a string pointer, a global's address. Also the value of a **literal pool** word an instruction loads (`ldr r0,[0x86e4]` where 0x86e4 holds the string's address), which is how an ARM literal gets an owning function at all; the pool word itself is a separate `read` row from the same instruction. Only pointer-sized reads of *non-writable* memory are followed. Also an address a **register pair** forms across instructions (`adrp x0,…; add x0,x0,#0x488`, `lui a0,…; addi a0,a0,0x25`), filed from the instruction that completes it. |
| `read` | The target is loaded from — including through a register an earlier instruction set to (part of) the address (`adrp x8,…; ldr w0,[x8,#0x1d0]`, `lui a1,…; lw a1,0x1d0(a1)`). |
| `write` | The target is stored to, likewise. |

### Addresses formed in two instructions

A fixed-width ISA cannot hold a whole address in one instruction, so it builds one
in two: AArch64 `adrp` + `add`/`ldr`/`str`, RISC-V `lui` or `auipc` +
`addi`/`lw`/`sw`/`ld`, MIPS `lui` + `addiu`/`lw`, PowerPC `lis` + `addi`/`lwz`. The
walk carries a register's constant to the instructions that fall after it and reads
the address off the instruction that completes it: `data` where that instruction
only forms the address, `read`/`write` where it accesses memory there. A carried
value lives for at most eight instructions, survives a call only in a callee-saved
register, and is never believed past a **join** — an instruction another branch,
switch case or function entry also reaches — so two bases meeting at a label form
nothing. The page or high half on its own is not the reference: an AArch64 `adrp`
page is a `data` row only when the run uses the page itself (`ldr x16,[x16]`, or
the `add x0,x0,#0` that completes a page-aligned symbol) or nothing the walk
follows completes it, never when the run only completes it into other addresses on
that page.

Shapes that build a number rather than an address do not file `data`: a copy of the
register, bitwise composition (`movk`, `ori`, `movt`) and a 32-bit add widened into a
64-bit register (RV64 `addiw`). Nor does a constant subtracted from a carried
address, which biases it: Swift's `sub x8,x8,#0x20` turns a string literal's address
into its string object, and the literal stays the reference. In an ELF shared object or PIE an absolute immediate
cannot be an address, so there only a value computed from the instruction's own
address (`auipc`, A32 `add rX,pc`) is carried; on x86-64 and AArch64 the PC-relative
form (`lea [rip+…]`, `adrp`) is already a decode-time constant and is carried as
before.

An address below `0x1000` is reported when the instruction formed it from the
program counter. A zero-based image keeps code and constants there: an arm64
dylib's first functions, the `.rodata` ld.lld puts first in a shared object or
PIE, firmware linked at 0. So `adrp x0,0x0; add x0,x0,#0x378`, `lea rax,[rip+…]`,
an `auipc` pair, an i386 GOT-relative `lea` and A32/Thumb `adr` all file their rows
there. The same value as a plain immediate (`mov x0,#0x378`) is still a number.

### One import, two addresses

An imported function has two addresses and the import's name is on both: the
**IAT/GOT slot** the loader fills in, and the **forwarding veneer**
(`jmp qword ptr [slot]`) a direct `call` can target. `unlace functions --filter
VirtualProtect` on a MinGW PE therefore answers with two entries — a veneer at
`0x1400079b0` and a slot at `0x14000d234` — and which of the two a given call
site references is a compiler decision, not something the question was about.

`--to` is answered over both: the veneer, the slot it jumps through, and any
other veneer through that same slot are one **alias class**, and the answer is
the same whichever member is asked for. The class comes from the decoded
forwarding jump, never from a shared name, so two unrelated functions that happen
to be called `init` are never folded together. The veneer's own `jmp [slot]` is
excluded from the answer — it is the other half of the callable, not a caller of
it. `target.aliases` lists the other members (empty for everything that is not an
import, which is nearly everything), and every row still carries the real
`to_address` it landed on, so an agent can see whether a call site went through
the veneer or straight through the slot.

Because the name is on both addresses, `--to VirtualProtect` is a selector that
matches two entries. It is still answered: the candidates are settled against the
alias class the walk found, and candidates that are all one class are one callable,
so the query proceeds at the class's code half — the veneer, which is the address
an agent goes on to `unlace decompile`. Candidates that are *not* one class are
genuinely different functions and keep the ambiguity error with every candidate
listed. So the fold never rests on the name: it rests on the decoded forwarding
jump, and the name only has to point the walk at the addresses to check.

```
# 2 references to VirtualProtect @ 0x1400079b0
# same import at 0x14000d234 (VirtualProtect) - a forwarding veneer and the pointer slot it jumps through
0x140001a9e	call	__write_memory.part.0+0x18e	CALL qword ptr [0x14000d234]
0x140001cce	read	_pei386_runtime_relocator+0x19e	MOV R12,qword ptr [0x14000d234]
```

### An export called through its own PLT stub

A shared library built without `-fvisibility=hidden`, `-Bsymbolic` or
`-fno-semantic-interposition` calls its own exports through `name@plt`, so the
name is on two functions: the export's body and the stub. A name selects the body
(it is what `unlace decompile` lifts), but nothing calls the body directly. So when
`--to`/`--from` is given a **name**, the alias class also takes in every forwarding
veneer whose slot the image's own dynamic relocations bind to that body (the
relocation's symbol is defined in the image at the body's address). The callers
through the stub are then the export's callers, and `target.aliases` lists the
stub and its GOT slot. The join is the relocation, never the shared name. An
**address** still answers for that address alone: `--to <body>` stays at the direct
references, and `--to <stub>` lists only its slot as an alias.

```
# 3 references to bump @ 0x1120
# same export at 0x1050 (bump) - its own PLT stub
# same export at 0x4018 (-) - the GOT slot its PLT stub jumps through
0x1137	call	bump_twice+0x7	CALL 0x1050
0x1140	jump	bump_twice+0x10	JMP 0x1050
0x1158	call	bump_and_read+0x8	CALL 0x1050
```

When the name also matches a function outside the answered class (for example a
stub whose forwarding jump the walk could not decode), the answer is still for the
selected address, and stderr says so with
`warning: "NAME" also names 0x...; this answer is for 0x... only, query that address for the rest`.

Flags: `--json`, `--kind call,jump,data,read,write,vcall,pointer`
(repeatable-by-comma filter), plus the shared `--mode`, `--option N V`, `--slice`, `--target`, `--sleighpath`.

**A pointer stored in data is a `pointer` row, not an instruction xref.** The
`xrefs` rows are references an instruction makes. A word in `.data` that holds a
function's address (an initialized function pointer, a vtable or callback table
entry) is a different fact, and no instruction makes it, so it is reported apart:
the image's own rebase/relocation metadata lists every such word, and `--to`
answers each word holding the target's address, `--from` each word inside a data
target. The source is the image's: Mach-O chained-fixup rebases or classic rebase
opcodes, ELF dynamic relocations (`SHT_RELR` and Android's `SHT_ANDROID_RELR`
included; x86, ARM, AArch64, RISC-V and PowerPC), PE base relocations.
`data_refs_coverage` says how much of it the rows cover, and `data_refs_reason`
why not all of it:

| `data_refs_coverage` | Meaning |
|---|---|
| `chained-fixups`, `rebase-opcodes`, `dynamic-relocations`, `base-relocations` | unlace read all of that metadata; `data_refs_reason` is `null`. An empty `data_refs` means no stored pointer holds the address. |
| `partial` | Some of the metadata could not be read (a relocation section whose `sh_link` is not the dynamic symbol table or whose size is not a whole number of entries, a table the dynamic section declares that no section covers, a PE base-relocation directory outside every section, an Android-packed table, a Mach-O fixup chain the walk could not follow to its end); the rows are what was read, and each row's `source` names the metadata. |
| `unsupported` | The image keeps metadata unlace does not read: a MIPS or SPARC image's dynamic relocations, a relocatable object's relocations, an `--emit-relocs` executable's static ones, an image of a kernel collection or dyld shared cache (`MH_DYLIB_IN_CACHE`), whose rebases the collection's chained fixups or the cache's slide info keep (unlace applies them, but does not list them). |
| `none` | The image keeps no pointer-relocation metadata (a non-PIE ELF executable, a PE without `.reloc` or whose base-relocation directory has size 0): its pointers are plain words. |

Under anything but a complete source, an empty `data_refs` means "not
enumerated", not "none stored". A word bound to an import is not listed; it holds
an address of another image. On x86 a relocated word inside a decoded instruction
that references the same address (a 32-bit PE's `push offset f`) is that
instruction's row, not a stored pointer, and is left out; a word past the end of
that instruction, such as a pointer table in `.text`, is still listed.

```
unlace xrefs fixture --to _audit_target
# 1 reference to _audit_target @ 0x1000003c8
0x1000003e4	call	_audit_direct_call+0x8	bl 0x1000003c8
# 1 data-held pointer to _audit_target @ 0x1000003c8 (chained-fixups)
0x100004008	pointer	_audit_func_ptr
```

Without `--json`, a `partial` or `unsupported` coverage gets its own `#` line
with the reason, so the text answer never reads as complete when it is not:

```
# 0 data-held pointers to audit_target @ 0x1370 (dynamic-relocations, partial: .rela.dyn (section 5): sh_link 999 is not the dynamic symbol table)
# data-held pointers to say @ 0x494 not listed (unsupported: MIPS dynamic relocations are not read: its local GOT entries are relocated without one)
```

`--kind` filters these rows too: `--kind pointer` gives only them, any other
`--kind` list leaves them out.

On arm64e an authenticated virtual call (`blraa x8, x17`) has no static target
in its own bytes, but `arm64evcall` (default on) resolves it from the vtable
slot's pointer-auth discriminator. When the slot holds one method of the image
(or, for a kernelcache entry, of the whole collection) the site is a `call` edge
to it, or a `jump` edge from a non-linking `braa` tail call; when it holds several, the site gets one `vcall` edge to each candidate.
`--to` a method therefore lists the virtual call sites that may reach it.

`--json` emits

```json
{"binary": "...", "direction": "to", "count": N,
 "target": {"name","address","address_hex",
            "aliases": [{"name","address","address_hex"}]},
 "coverage": {"decoded": true, "section": "__TEXT,__text",
              "code_section": true, "executable": true,
              "unwalked": [{"name","address","address_hex","section"}],
              "notes": ["..."]},
 "xrefs": [{"address","address_hex","kind",
            "from_address","from_address_hex","to_address","to_address_hex",
            "from_function": {"name","address","address_hex"},
            "to_function":   {"name","address","address_hex"},
            "instruction": "CALL 0x1030"}],
 "data_refs_coverage": "chained-fixups|rebase-opcodes|dynamic-relocations|base-relocations|partial|unsupported|none",
 "data_refs_reason": "... or null",
 "data_refs_count": N,
 "data_refs": [{"kind": "pointer", "from_address","from_address_hex","from_name",
                "to_address","to_address_hex","to_name","width","source"}]}
```

`count` and `xrefs` are the instruction rows alone; `data_refs` carries the stored
pointers, `from_address` being the word and `from_name` the data object holding it.
`coverage` says what the walk examined; see below.

Both ends of every edge are always spelled out, so a consumer never has to infer
which one `address` meant; `address` itself is the end the query did not already
name (the referencing site for `--to`, the referenced location for `--from`).
`from_function` / `to_function` are `null` when nothing owns that address — a
`.rodata` string has no containing function. Without `--json` the output is a `#`
header line naming the query followed by one tab-separated row per reference.

```
# 1 reference to __cxa_finalize @ 0x1030
0x1102	call	_FINI_0+0x22	CALL 0x1030
```

This is a query, not an engine change: it loads the binary once through the same
in-process seam `decomp_all` uses (`bootstrap_from_object` →
`commit_pending_analysis`), then reads the references out of the p-code the SLEIGH
lifter already emits for every discovered function
(`unlace-analysis/src/listing/xrefs.rs`). It commits nothing into the engine and
changes no emitted C. Function discovery is the `unlace functions` inventory, which
the walk then extends by following the call graph out of it, so a callee the
inventory missed is still covered.

`--mode` is **not** resolved through `auto` here, unlike the decompiling surfaces:
`auto` selects `aggressive` under 500 KiB, and `aggressive` is a preset for the
quality of emitted *C*. Two of the passes it turns on cost a whole extra decode of
the program apiece and answer nothing a reference query reads — the analysis-tier
Listing walk (whose recursive descent `xrefs` repeats itself over the same bytes)
and `operand_refs` (whose scalar markup `xrefs` recomputes from the p-code it
already has). So the query surface defaults to the shipped defaults, and
`unlace xrefs --mode aggressive` still asks for the full analysis bundle explicitly.
On a 466 KB obfuscated i386 image the two skipped decodes were 1.08 s and 0.58 s of
a 3.4 s answer that is byte-identical without them.

Dropping the Listing does **not** drop the discovery it fed. The query surface takes
the same DIV-20/DIV-68 discovery flags every other surface does (`funcstart_patterns`,
`aif`); it just consumes them itself, from its own decode:

* the `<patternpairs>` prologue starts go straight into the walk's seed set;
* the speculative gap-walk (`aif`) runs over the partition the walk leaves behind,
  and the functions it accepts are walked like any other, so their references join
  the answer. Without it, a function reached only through a function-pointer table
  is in no seed set and `--to` loses every call site inside it — measured on a
  stripped i386 PE as 61 of one function's 174 callers.

The address you ask about is itself a seed. A recursive descent answers for the code
it can reach, and an entry with no inbound CALL edge is not reachable from any seed
set, so `unlace xrefs --from <that entry>` used to answer `count: 0` about a function
that plainly has references. It is now walked last, after the seeded descent has
drained, so it can only add coverage — an address the walk already decoded is
attributed exactly as before, and an address that does not decode is not recorded as
a function at all.

### Code outside the code sections

The walk decodes the sections the linker marked as code: ELF `SHF_EXECINSTR`, Mach-O
`S_ATTR_PURE_INSTRUCTIONS`/`S_ATTR_SOME_INSTRUCTIONS`, PE `IMAGE_SCN_MEM_EXECUTE`.
The loader obeys the segment, so memory can be executable without being marked: an
Apple toolchain links a function placed in `__TEXT,__const` with no instruction
attribute although `__TEXT` is `r-x`, a firmware link script leaves `.ramfunc` `WA`
in an `RWE` `PT_LOAD`, and GNU ld puts AArch64 `.rodata` in the `R E` segment. The
walk does not decode that memory by itself (it is mostly strings and tables, and
`unlace functions` leaves Mach-O symbols there out), but **an explicit `--from` source there
is decoded as code when the image says it is code**: a direct call or branch the
walk decoded targets a symbol there, or the ELF symbol table declares a function
(`STT_FUNC`, its Thumb bit ignored) at it. A call through a slot is not evidence;
its target is the slot. Nor is a call alone: on an ARM image an instruction decoded
in the wrong mode reads as a `bleq` into the strings beside the code, so an address
no symbol names is not decoded however it is reached.

```
$ unlace xrefs unflagged_macho_arm64 --from _middle
note: 0x1000003fc is in __TEXT,__const, which the image maps executable but does not mark as code: it was decoded as code because it was asked about and a decoded direct call or branch targets the symbol _middle there (other queries do not walk it)
# 1 reference from _middle @ 0x1000003fc
0x1000003e4	call	_goal	@0x1000003fc	bl 0x1000003e4
```

The section must lie in a segment the image maps executable (ELF `PF_X`, Mach-O
`initprot` execute) and have a type that can hold code: not a Mach-O literal,
pointer or zero-fill section (`__TEXT,__cstring` stays data), not an ELF string,
symbol or relocation table. An address the ELF symbol table declares a data object
(`STT_OBJECT`) is never decoded, and neither is one nothing calls and no function
symbol names: an x86-64 image from GNU ld before binutils 2.31, and an AArch64 one
from any GNU ld, has `.rodata` in the `R E` segment, and a string there decodes to
plausible jumps. A Mach-O symbol has no type, so a symbol alone is not evidence;
such an address answers `count: 0` with `coverage.decoded: false`, and
`unlace disassemble --as code` reads its bytes.
Only the source's own body is read: a call out of it is a row, and its callee is
walked under the ordinary rules. `--to` decodes nothing new, so `--to _goal` still
misses `_middle`'s call; `coverage` names the code it skipped instead. A PE section
is its own mapping unit, executable and walked or not executable at all, so PE has
no such gap.

`coverage` is in every `--json` answer:

| Field | Meaning |
|---|---|
| `decoded` | The walk decoded an instruction at `target.address`. `false` with `count: 0` means nothing was examined there, not that the code references nothing. |
| `section` | The section the address is in (`__TEXT,__const`, `.rodata`); `null` in none. |
| `code_section` | That section is marked as code, so every walk decodes it. |
| `executable` | The image maps that memory executable. `null` when it is in no section, or for a relocatable object. |
| `unwalked` | The targets of decoded direct calls and branches that lie in executable memory not marked as code, that a symbol names, and that the walk did not decode. The references they make are in no answer; `--from` one decodes it. |
| `notes` | The sentences also printed on stderr as `note:`. A `--from` answer gets one unless it is code decoded in a code section; a `--to` answer gets one while `unwalked` is not empty, and when the image is one entry of a kernel collection and the address is in another entry or in none ([`--option kernelcache`](#--option-kernelcache-id--one-entry-of-an-apple-kernel-collection)). |

```
$ unlace xrefs unflagged_macho_arm64 --to _goal
note: 2 targets of decoded calls or branches were not walked, because their sections are mapped executable but not marked as code: 0x1000003fc (_middle, in __TEXT,__const), 0x100000404 (_quiet, in __TEXT,__const). References made from them are not in this answer; `unlace xrefs --from <address>` decodes one
# 1 reference to _goal @ 0x1000003e4
0x1000003ec	call	_direct_goal	bl 0x1000003e4
```

The descent also follows a **jump table**. A computed jump has no static successor,
so the walk used to stop dead at every switch dispatch and the case bodies — with
every reference they form — were invisible: on a stripped i386 PE, `unlace strings
--filter "Product Already Registered"` answered `xrefs_count: 0` and no owning
function for a message the window procedure plainly pushes. The table base is the
address the dispatch itself materializes, and its entries are read out of read-only
image content while each lands in the same executable section as the dispatch; the
first word that is not one ends the table. The case bodies are walked as part of the
**dispatching function**, so the message above now answers with the handler rather
than with an address inside it. An import veneer's `jmp [slot]` is not a table (its
slot is a data operand, not a materialized constant) and is unaffected.

Real x86-64 compilers write neither half of that shape: the base lands in a register
one to a few instructions ahead of the jump and the entries are signed 32-bit
displacements from it, gcc measuring them from the table and MSVC from the image
base. The walk therefore also asks what the branch register holds, stepping back over
the already-decoded instructions that feed it, and reads a displacement table where
they compose one. How far the table runs comes from the switch's own range check —
`cmp $0xa,%r11d; ja default` is eleven cases — because two such tables laid back to
back are indistinguishable from one long one. Without a range check to read, nothing
is followed. This is what puts the callees inside a `switch` on
`unlace decompile-graph`'s callee list.

A DEX file or an APK has no object-file view, so `unlace xrefs` answers for it from
the `invoke` call graph instead (`dex/links.rs`): every method reference is
resolved across the APK's DEX files to the method it runs, through the
superclass chain for an inherited method. `--to <method>` lists the call sites in
every file; `--from <method>` lists what the method calls, a framework method no
loaded file defines appearing by name with `-` for its address. `call` is the
only kind.

```console
$ unlace xrefs two.apk --to demo::Hello::add
# 4 references to demo::Hello::add @ 0x368
0x458	call	demo::Hello::many	invoke-static demo.Hello.add(II)I
...
0x1016c	call	demo::Other::twice	invoke-static demo.Hello.add(II)I
```

A target nothing references is exit `0` with `count: 0` — an answer, not a
failure. A name that resolves to nothing is exit `1` with the reason on stderr; a
malformed command line is exit `2` with the usage block.

## `unlace raw-pcode` — instruction-level SLEIGH output

```
unlace raw-pcode ./a.out main --count 10
unlace raw-pcode ./a.out 0x401000 --count 1 --json
unlace raw-pcode ./a.out 0x401000-0x401020 --json
unlace raw-pcode ./a.out main --follow --json
```

```text
# 1 instruction at main @ 0x40071d (0x40071d..0x40071e, 1 bytes)
0x40071d: 55  PUSH RBP
  (unique,0x4f900,8) = COPY (register,0x28,8)
  (register,0x20,8) = INT_SUB (register,0x20,8), (const,0x8,8)
  STORE (const,0x3,8), (register,0x20,8), (unique,0x4f900,8)
```

Each instruction's p-code exactly as SLEIGH lifts it, beside the bytes it
consumed and its disassembly, before any decompiler analysis, simplification or
SSA construction (`decompile --raw` prints the decompiler's IR after its
passes). The operand, the flags and the window are `unlace disassemble`'s: a name
lists its function extent, a bare address 64 bytes, and `--count`, `--bytes` or
a `0xstart-0xend` range bound the walk; a derived walk stops at 1024
instructions. A window the caller bounded is answered without the whole-image
discovery walk when that walk could not change it, as for `disassemble`.

The straight line is lifted forward from the start and never guessed: it stops
at the first instruction that does not lift or that would cross the end of the
window or of mapped memory, keeps what it lifted on stdout (text `# stopped at`,
JSON `error`), prints `error:` on stderr and exits `1`. `stop_reason` is
`range_end`, `instruction_limit`, `mapped_end` or `decode_error`, and `end` is
the exclusive end of what was lifted. `truncated` means what it means for
`disassemble`, that the 1024-instruction cap on a derived walk ended it (text:
`# truncated at`), and also that a lift failed; a `--count` the walk met is not
truncation. A walk the end of mapped memory cut short gets `disassemble`'s
note. A start in a non-executable data section is lifted anyway, with a
`note:` on stderr (and in `notes`).

`--json` is `disassemble`'s envelope with `kind: "pcode"` — `binary`, `kind`,
`target` (`name`, `address`, `address_hex`), `start`/`start_hex`,
`end`/`end_hex`, `count`, `bytes`, `truncated`, `notes` — then `stop_reason`,
`error` (`address`, `address_hex`, `message`, or null) and `instructions`. Each
row has `address`, `address_hex`, `size`, lowercase hex `bytes`, `mnemonic`,
`operands` and the ordered `ops`. Each op has the SLEIGH `opcode`, an `output`
varnode or null, and ordered `inputs`; each varnode has its address `space`,
`offset`, `offset_hex` and byte `size`. A `const` offset is the constant itself;
the first input of `LOAD`/`STORE` is the accessed space's id, and a `BRANCH` or
`CBRANCH` into `const` is a branch by that many ops inside the same lift.

When SLEIGH lifts a delay slot with its branch (a MIPS `jr`), the row's `size`
and `bytes` cover both and its ops include the slot's before the branch;
`--count` counts the pair as one. A MIPS unaligned pair (`lwl`/`lwr` and the
like) lifts as the decompiler lifts it: one half makes the whole access and
the other has no effect. An odd ARM32 address is a Thumb code pointer:
it lifts as Thumb at the even address, inside a function too, in a decode
context scoped to the query. `--isa arm` with an odd address is an error, a
range is read literally, and other architectures keep odd addresses.

`--follow` walks direct flow from the start instead and groups the lifts into
blocks. Successors are read the way the decompiler's flow reads them: a branch
into `const` stays inside the lift, ops after an unconditional transfer are
dead, and a lift falls through unless its last live op is `BRANCH`,
`BRANCHIND` or `RETURN`. So a predicated instruction (ARM `movle`, x86
`CMOVG`) lists the next address twice, as a `branch` and as its `fallthrough`,
and the walk goes on; a call is assumed to return and is not entered. The
window is `--bytes` or the range, else the function extent (64 bytes outside
any function); `--count` caps the lifts (1024 by default), and a failed lift is
reported once however many edges reach it. JSON has `binary`, `kind: "flow"`,
`target`, `start`, `range_end` (exclusive bound of the window, not a claim every
byte below it was lifted), `complete`, `instruction_count`, `notes`, `issues` and
`blocks` (`start`, `start_hex`, `successors`, `instructions`). An edge has a
`kind` (`branch`, `fallthrough`, `indirect`, `unresolved`) and a `target`
(null when unknown). `issues` lists `indirect_branch`, `out_of_range`,
`overlapping_instruction`, `instruction_limit`, `decode_error` (with its
`message`) and `unsupported_pcode_flow` (a relative branch that leaves the
lift); `complete` means the bounded walk met none of them, not that every
runtime path is proven. A decode error exits `1` with the graph already built.

## `unlace disassemble` / `unlace read` — instructions or bytes, when the pseudocode is not enough

```bash
unlace disassemble ./a.out main                    # a function, whole extent
unlace disassemble ./a.out main --json             # machine-readable
unlace disassemble ./stripped.bin 0x8049850 --addr # a raw address
unlace disassemble ./a.out 0x1140-0x11a0           # an explicit range
unlace disassemble ./a.out 0x2010 --addr --bytes 64  # bytes no function owns
unlace read ./a.out 0x100003f30 --addr --bytes 96  # a hexdump of a data address
unlace disassemble ./packed.bin 0x2010 --addr --as code   # decode data as code anyway
```

The floor to fall back to when the ceiling gives way. Every RE agent that asked
for this had already tried decompiling: a function with no recovered body, a
dispatcher emitted as `switch(0)`, an indirect call through a stack buffer the
program decrypts at runtime. When the pseudocode cannot answer, the instructions
still can — and until now the only way to see one was to leave unlace for
`objdump`.

The target is a **name**, an **address**, or a **range**:

| Target | What is listed |
|---|---|
| `main` | The function's extent — the same extent `unlace functions` reports as `size`. On a DOS program that is where the function's flow ends, and a note names the range holding the bytes up to the next function. A name is resolved as a symbol first, so a function really called `abc` is never read as `0xabc`. |
| `0x8049850` (`--addr` for bare hex) | That function's extent if the address is a discovered entry; otherwise 64 bytes from exactly there. |
| `0x1140-0x11a0`, `0x1140..0x11a0` | Exactly that half-open span — the direct replacement for `objdump -d --start-address=.. --stop-address=..`. |

`--count N` stops after N listed entries and `--bytes N` after N bytes; either
overrides the derived extent, and a listing stops at whichever limit it reaches
first. Also accepted: `--as`, `--follow`, `--json`, plus the shared `--mode`,
`--option N V`, `--slice`, `--target`, `--sleighpath`.

```
$ unlace disassemble ./fauxware main --count 9
# 9 instructions at main @ 0x40071d (0x40071d..0x40073e, 33 bytes)
0x40071d      55                    PUSH RBP
0x40071e      4889e5                MOV RBP,RSP
0x400721      4883ec40              SUB RSP,0x40
0x400725      897dcc                MOV dword ptr [RBP + -0x34],EDI
0x400728      488975c0              MOV qword ptr [RBP + -0x40],RSI
0x40072c      c645f800              MOV byte ptr [RBP + -0x8],0x0
0x400730      c645e800              MOV byte ptr [RBP + -0x18],0x0
0x400734      bf15094000            MOV EDI,0x400915
0x400739      e8d2fdffff            CALL 0x400510
```

Address, raw bytes, instruction. The instruction text carries exactly **one**
space between mnemonic and operands — the same spelling `unlace xrefs` puts in its
`instruction` field, so one `grep 'CALL 0x400510'` matches both surfaces and the
JSON. `--json` emits

```json
{"binary": "...", "kind": "code", "target": {"name","address","address_hex"},
 "start": N, "start_hex": "0x..", "end": N, "end_hex": "0x..",
 "count": N, "bytes": N, "truncated": false, "notes": [],
 "instructions": [{"address","address_hex","size","bytes","mnemonic","operands","text"}]}
```

`bytes` on a row is that instruction's own bytes as contiguous lowercase hex
(`"4889e5"`); `end` is one past the furthest byte the listed instructions cover —
the last one's end, except where `--follow` rows overlap — so a truncated listing
hands back the address to resume from. `kind` is `"code"` here
and `"data"` in the byte view below.

Bytes the translator will not decode are listed in place as `.byte` rows and the
walk continues — a listing that ran into inline data says so where it happened
instead of stopping silently. How far one such row reaches depends on the
architecture. Where any address can start an instruction the row is one byte, and
the walk tries the next. Where instructions must be aligned, code can only resume
on that grid, so the row runs to the next boundary and the listing stays on it:

```
0x10020       b8feffff              .byte 0xb8,0xfe,0xff,0xff
```

rather than a `.byte 0xb8` at `0x10020` followed by rows at `0x10021`, `0x10025`
and `0x10029` — addresses no ARM instruction can begin at. The grid is the
alignment the rows already decoded all share, so an ARM listing of 4-byte rows
resumes on 4 and a Thumb listing that has decoded a 2-byte row resumes on 2.
Staying on the grid is also what lets the literal pool below be recognized at
all: a pool word is only folded when it starts a decoded row.

### Literal pools are listed as data

A constant that will not fit an ARM/MIPS/PowerPC immediate is parked in `.text`
beside the code that uses it and loaded PC-relatively, so a function's own extent
contains words that are not instructions. Decoded, they are a lie: `main` in the
`1337ARM` crackme ended

```
0x8454        10a89de8              ldmia sp,{r4,r11,sp,pc}
0x8458        39050000              andeq r0,r0,r9, lsr r5
```

where `0x8458` is the success constant `0x539` the `ldr` at `0x8440` loads, and
`andeq` is four bytes nothing executes. Such a word now lists as the constant it
holds, with the reason on **stderr** (and in `notes`):

```
0x8458        39050000              .word 0x00000539
```

The evidence is inside the listing and nowhere else: some instruction **in the
listed range** spells the address out and reads it, and none branches to it. A
word is left decoded if it is in a writable section, if a function symbol sits on
it, if it is unaligned or not 1/2/4/8 bytes wide, or if its width does not tile a
whole number of decoded rows — so no address in the listing ever moves, folded or
not. The width is the width of the **access**, not of the address: `ldrh
r0,[0x1003c]` reads two bytes out of a four-byte slot, and folds nothing. Listing the word on its own contains no such load, which is the escape hatch
when the raw decode is what you want:

```
$ unlace disassemble ./1337ARM.bin 0x8458-0x845c
0x8458        39050000              andeq r0,r0,r9, lsr r5
```

The `mnemonic` is `.byte`/`.short`/`.word`/`.quad` by width and `operands` is the
value zero-padded to it; the row's `bytes` are the image's, as for any other row.

### Branch targets a straight line walks over — and `--follow`

Decoding forward from one end assumes every byte starts an instruction or is
inside one. Hand-written and obfuscated code breaks that on purpose: a two-byte
`EB 01` jumps over one junk byte, and from the junk byte on the listing is a
reading of instructions the program never executes. The rows that come back are
not merely missing one — they are wrong, and nothing in them says so:

```
$ unlace disassemble ./corrupt.exe 0x43d060 --addr --count 70
0x43d08c      eb04                  JMP 0x43d092
0x43d08f      eb01                  JMP 0x43d092
0x43d091      c2aceb                RET 0xebac          <- covers 0x43d092
...
0x43d0ad      e9c0c89504            JMP 0x4d99972       <- outside the image
0x43d0c0      e83492aae2            CALL -0x1d119d07    <- not in the bytes
```

Two things now happen. Every listing reports the addresses **its own branches
name** that no row of it starts at, on **stderr** and in `notes`:

```
note: the decode ran across 3 addresses this range's own branches name --
0x43d092, 0x43d0ae, 0x43d0c1 -- so no row starts at them; the instruction printed
over each one, and the rows after it until the decode re-synchronizes, spell bytes
the program never executes that way -- re-run with --follow to decode from those
addresses too
```

Only targets inside the listed span are reported: a branch out of the range says
nothing about the range. On ordinary compiler output there is nothing to report —
across ~800 vendored fixture functions the note fires on eight, every one of them
a real desynchronization.

`--follow` then decodes from every address flow from the start reaches — the
targets of its branches and calls, to a fixpoint over whatever the new rows
themselves branch to. One re-anchor is not enough: at `0x43d092` the very next
instruction is another `EB 01`, and only following that one too reaches the real
`0x43d096`.

```
$ unlace disassemble ./corrupt.exe 0x43d060 --addr --count 70 --follow
0x43d08f      eb01                  JMP 0x43d092
0x43d091      c2                    .byte 0xc2
0x43d092      ac                    LODSB ESI
0x43d093      eb01                  JMP 0x43d096
...
0x43d0c3      aa                    STOSB ES:EDI
0x43d0c4      e2cc                  LOOP 0x43d092
```

— a LODSB/STOSB decryption loop with its back edge, where the straight line had a
call and a jump that are not in the file.

`--follow` never lists **less** than the plain listing: bytes no flow reaches are
still listed, decoded straight-line in between and spelled `.byte` where they do
not tile an instruction, and the two listings cover the same span. It is off by
default because it costs a second walk and a straight line is the right answer
for compiler output.

Where two reachable paths read the same bytes as different instructions — a
conditional branch into the middle of the instruction it skips, a jump back into
an instruction, a `75 01` hop over a junk `e8` lead byte — **both rows are
listed**, each path decoded until it meets an address the other already starts a
row at, so rows can overlap under `--follow` and only under it. A note names the
rows that start inside another:

```
$ unlace disassemble ./fixture.dylib 0x240 --addr --bytes 12 --as code --follow
note: --follow decoded from one address the straight line would have walked over -- 0x245 --; ...
note: 3 rows start inside another listed row -- 0x245, 0x249, 0x24a -- where two reachable
paths read the same bytes as different instructions; --follow lists both readings, so these
rows overlap rather than tile
0x240         85ff                  TEST EDI,EDI
0x242         7401                  JZ 0x245
0x244         b8b82a0000            MOV EAX,0x2ab8       <- the fall-through reading
0x245         b82a000000            MOV EAX,0x2a         <- the branch target's
0x249         00c3                  ADD BL,AL
0x24a         c3                    RET
0x24b         c3                    RET
```

Rows stay in address order, and `end` (with `bytes`) is one past the furthest
byte any row covers, which under overlap need not be the last row's own end.
`--count N` lists the N lowest-addressed rows, however late flow reaches one of
them, spending at most four decodes per row to find them, so a staircase of
ever-lower branch targets cannot make a short listing decode its whole window (a
target the walk did not get to is reported as past the budget); as in the plain
listing, a `--count` that runs out is the length you asked for and does not set
`truncated`, which only the 1024-instruction cap below sets.

A branch target `--follow` still has no row for is reported with the reason that
is true of it, each with its own move, and is never also counted among the
addresses it decoded from:

| Reason in the note | Move |
|---|---|
| only bytes no flow from the start reaches branch there (the straight-line fill) | disassemble from it on its own |
| flow reaches it and the bytes there do not decode as an instruction | none: the branch, not the listing, is suspect |
| the window ends at or before it, inside the instruction straddling the end | widen `--bytes` or the range |
| the `--count N` budget (or the 1024-instruction cap) ran out before it | raise `--count` |

### The byte view

An instruction listing is the wrong answer for a data address, and for a while it
was the only one on offer. An agent that asked unlace for the encoded globals at
`0x100003f30` got `ADD byte ptr [RCX],AL` / `OR CL,byte ptr [RBX]` — a correct
decode of `00 01 02 03 ..` and a lie about the program — and left for `xxd`.

So the target picks its own rendering, and `--as` overrides it:

| `--as` | What is listed |
|---|---|
| `auto` (default for `disassemble`) | Instructions, unless the start address is in a section the loader marks as data and not as code (`.rdata`, `.rodata`, `__TEXT,__const`) — then bytes, with the reason on **stderr**. A discovered function entry is always code, wherever it was linked. |
| `code` | Instructions, whatever the section says. A packer puts real code in `.data`. |
| `data` (default for `unlace read`) | Bytes, whatever the section says. |

`unlace read` is the same command with `--as data` as its default — the spelling to
reach for when what you want is the bytes, not a view of them as instructions.

```
$ unlace read ./crackme 0x100003f30 --addr --bytes 96
# 96 bytes at 0x100003f30 (0x100003f30..0x100003f90)
0x100003f30   00 01 02 03 04 05 06 07 08 09 0a 0b 0c 0d 0e 0f  |................|
0x100003f40   10 10 10 10 10 10 10 10 10 10 10 10 10 10 10 10  |................|
0x100003f50   20 20 20 20 20 20 20 20 20 20 20 20 20 20 20 20  |                |
0x100003f60   25 73 00 43 72 61 63 6b 6d 65 20 4c 65 76 65 6c  |%s.Crackme Level|
```

Sixteen bytes a row, space-separated, with the printable-ASCII gutter — `xxd -g1`
with unlace's own address column, so the two are diffable. `--json` replaces
`instructions` with the contiguous span and its rows:

```json
{"binary": "...", "kind": "data", "target": {...},
 "start": N, "start_hex": "0x..", "end": N, "end_hex": "0x..",
 "count": N, "bytes": N, "truncated": false, "notes": ["..."],
 "hex": "000102030405060708090a0b0c0d0e0f",
 "rows": [{"address","address_hex","size","bytes","ascii"}],
 "fixups_coverage": "chained-fixups", "fixups_reason": null,
 "fixups": [{"address","address_hex","size","kind","symbol","addend",
             "target","target_hex","file_bytes","image_bytes","returned"}],
 "provenance": [{"start","start_hex","end","end_hex","size","source",
                 "file_offset","file_offset_hex","segment","overlaps"}]}
```

`hex` is the whole span in one piece and `rows[].bytes` is that same string cut
into sixteens — use either, never both. `count` is the number of listed entries
in both views (instructions, or hexdump rows); `bytes` is the span. A byte view
honors the requested end exactly, where an instruction listing overshoots to the
end of the instruction that straddles it. `notes` carries anything the command
would have said on stderr, so a `--json` caller never has to read two streams.

The bytes are the **load image's**, the ones the decompiler and every other
surface read, and that is not the file wherever a load-time fixup lands. A
Mach-O chained-fixup rebase or an ELF `RELATIVE` slot holds the pointer the
loader stores, not the chain word or the zero on disk; a chained **bind** holds
a zero, unlace's placeholder for the address the loader looks up in another image
at run time. So every fixup slot the span overlaps is listed whole in `fixups`:

| Field | What it is |
|---|---|
| `kind` | `rebase` (an address in this image, which the loader slides), `bind` (a symbol's address, which the loader looks up: a chained bind, an ELF `GLOB_DAT`/`JUMP_SLOT`), or `relocation` (any other ELF dynamic relocation, which unlace does not apply). |
| `symbol`, `addend` | The symbol a bind or relocation names, as the image spells it (`_malloc`), and a bind's addend; `null` where there is none. |
| `target` | The value the loader stores, where this image alone determines it: a rebase's target, a bind to a symbol the image defines. `null` for an import. |
| `file_bytes`, `image_bytes` | The slot's bytes in the file (`null` past the segment's file content) and in the load image. |
| `returned` | What `hex`/`rows` hold there: `file` (the file's own bytes), `applied` (the loader's value, `target`), or `placeholder` (zero standing in for an import's address). It is decided by comparing `image_bytes` with `file_bytes`, so a slot whose file bytes already hold `target` says `file`: GNU ld writes x86-64 `RELATIVE` targets in place, and a `REL` or `RELR` slot keeps its addend, the target, there. |

`fixups_coverage` names the metadata the list came from — `chained-fixups`
(Mach-O `LC_DYLD_CHAINED_FIXUPS`), `dynamic-relocations` (a linked ELF's
dynamic relocation tables, `SHT_RELR` included), `partial` (some of an ELF's
tables, or of a Mach-O's fixup chains, could not be read, and `fixups_reason`
says which; the slots they relocate are missing from `fixups` and hold the
file's bytes), or `none`, where `fixups` is empty. `fixups_reason` is `null`
otherwise. `none` is a PE at its preferred base or a classic Mach-O, whose rebased
words are already the unslid pointers and whose bytes are the file's wherever
`provenance` below says `file`, and a relocatable object (`.o`, `.obj`), whose
bytes are unlace's own layout of it with the relocations it supports applied,
which this list does not cover.
`returned` says `file` where the loader keeps the file's own bytes. A span gets
one note, naming up to three slots, when it
overlaps anything but a rebase whose bytes already are its target: a bind, an
applied slot, an unapplied relocation, or a rebase whose file word is not yet
its target (a chain word, or a `RELA` slot's zero):

```
$ unlace read ./fixture.dylib 0x4000 --addr --bytes 8
note: these bytes overlap a load-time fixup slot: 0x4000 bind _malloc (unlace's zero
placeholder for an address the loader looks up at run time; the file holds
0000000000000080) -- `--json` lists each in `fixups`
# 8 bytes at malloc @ 0x4000 (0x4000..0x4008)
0x4000        00 00 00 00 00 00 00 00                          |........|
```

Where the bytes come from is the other half. The load image answers for a
segment's whole memory size, and the file need not back all of it: a `.bss`
(an ELF `p_memsz` past its `p_filesz`), a Mach-O segment whose `vmsize` runs past
its `filesize` (`__PAGEZERO`, which holds nothing in the file, or the page
Apple's ld64 rounds `__LINKEDIT` up to), a PE section whose `VirtualSize` runs
past its raw data. unlace reads that memory as zeroes, as the decompiler always
has. `provenance` cuts the span wherever the source changes, so a zero the file
holds and a zero unlace filled in no longer look alike. The ranges tile
`[start, end)` exactly:

| Field | What it is |
|---|---|
| `source` | `file` (the file's bytes from `file_offset` on, which are the listed bytes except at a slot `fixups` lists), `zero-fill` (memory the segment declares past the bytes the file holds for it), `repaired` (file-backed bytes unlace rewrote before parsing the image: an ELF section table it cannot read cleared, a PE's DOS magic set to `MZ`, its data-directory count clamped; the file holds other bytes at `file_offset`), or `unknown` (an image no segment of the file describes: a relocatable object, whose layout is unlace's own, or a TE or MZ image). |
| `file_offset` | Where the range starts in the file, counted from the file's first byte, so a fat Mach-O's slice offset is included. `null` unless `source` is `file` or `repaired`. |
| `segment` | The segment holding the range, as the image declares it: `index` (its 0-based entry in the table that declares it: the ELF program header table, as `readelf -l` numbers it; the Mach-O load commands, as `otool -l` does; the PE section table, as `objdump -h` does; `null` for the PE header page), `name` (the Mach-O segment or PE section; `null` for an ELF `PT_LOAD` and for the PE header page), `start`/`start_hex` and `size` (`vmaddr` and `vmsize`, `p_vaddr` and `p_memsz`, a section's address and `VirtualSize`), `file_offset` and `file_size` (the bytes unlace reads from the file for it: `filesize`, `p_filesz`, a section's raw data up to its `VirtualSize`), and `permissions`. `null` where `source` is `unknown`. |
| `overlaps` | Every other segment that declares the range's addresses, below; empty for nearly every image. |

`permissions` is `r`, `w` and `x`, each or `-`, from Mach-O `initprot`, ELF
`p_flags` or a section's `IMAGE_SCN_MEM_READ`/`WRITE`/`EXECUTE` bits; the PE
header page is `r--`, as Windows maps it. A segment that declares no read
access (`__PAGEZERO`'s `---`, a `PT_LOAD` without `PF_R`, a section without
`IMAGE_SCN_MEM_READ`) is listed all the same. Zero fill, repaired bytes and an
unreadable segment are also notes, on stderr and in `notes`, and the text
view's rows do not change:

```
$ unlace read ./fixture 0x0 --addr --bytes 16
note: zero fill, not file bytes: 0x0..0x10 in __PAGEZERO (0x0 bytes in the file,
0x100000000 in memory) -- unlace reads a segment's memory past what the file holds
for it as zeroes; `--json` lists each range's source in `provenance`
note: no read access: 0x0..0x10 in __PAGEZERO (permissions ---) -- the image
declares the segment unreadable; unlace lists its bytes anyway
# 16 bytes at Reset @ 0x0 (0x0..0x10)
0x0           00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00  |................|
```

A read across the end of `__LINKEDIT`'s file content comes back in two ranges:

```json
"provenance": [
  {"start_hex": "0x1000102d8", "end_hex": "0x1000102e0", "source": "file",
   "file_offset": 33496, "file_offset_hex": "0x82d8",
   "segment": {"name": "__LINKEDIT", "start_hex": "0x100010000", "size": 16384,
               "file_offset": 32768, "file_size": 736, "permissions": "r--"}},
  {"start_hex": "0x1000102e0", "end_hex": "0x1000102e8", "source": "zero-fill",
   "file_offset": null, "file_offset_hex": null, "segment": {"name": "__LINKEDIT", ...}}]
```

An image can also declare an address more than once: two `PT_LOAD`s over one
page from different file offsets, a Mach-O segment or PE section whose extent
runs into another's. The load image serves one of them, the same one for every
surface: it orders the segments by start address, segments that start together
in the order the image's table lists them, ends each one's zero fill where the
next one starts, and reads an address from the first segment that covers it.
So the first-listed of two segments at one address wins, a lower-starting
segment's file bytes win over a higher-starting one's, and any segment's file
bytes win over another's zero fill. That is unlace's static choice, not a
loader's: Linux maps `PT_LOAD`s in program-header order with `MAP_FIXED`, so the
last one wins, a whole page at a time, and Ghidra puts the later one in default
memory and the earlier one in an overlay. The bytes and the range's `source`, `file_offset` and
`segment` stay the served segment's. Each other segment that declares any of
the range's addresses is listed in `overlaps`, as `{source, file_offset,
file_offset_hex, segment}`: what that segment holds there (`file`, `repaired` or
`zero-fill`), where its bytes for the range start in the file, and the segment
in the same shape as above. The span is cut wherever that set changes, so every
overlap covers its whole range. Segments that only meet (`p_vaddr + p_memsz` at
the next `p_vaddr`) or share a page without sharing a byte are not overlaps,
which also means a page Linux would replace whole is not listed for the bytes
outside the later segment. A span with any overlap gets one note. Two 16-byte
`PT_LOAD`s at `0x401000`, from file offsets `0x1000` and `0x2000` (Linux 6.8 maps
the second's `ff ee dd ...` there):

```
$ unlace read ./ab.elf 0x401000 --addr --bytes 16
note: overlapping segments: 0x401000..0x401010 is read from file offset 0x1000 in
the PT_LOAD at 0x401000 (program header 0), and the PT_LOAD at 0x401000 (program
header 1) maps it from file offset 0x2000 -- the image maps these addresses more
than once; unlace orders its segments by start address, equal starts in table
order, ends each one's zero fill where the next starts, and reads the first that
covers an address; `--json` lists the others in each range's `overlaps`
# 16 bytes at sub_401000 @ 0x401000 (0x401000..0x401010)
0x401000      11 22 33 44 55 66 77 88 99 aa bb cc dd ee ff c3  |."3DUfw.........|
```

```json
"provenance": [
  {"start_hex": "0x401000", "end_hex": "0x401010", "source": "file",
   "file_offset": 4096, "file_offset_hex": "0x1000",
   "segment": {"index": 0, "name": null, "start_hex": "0x401000", "size": 16,
               "file_offset": 4096, "file_size": 16, "permissions": "r-x"},
   "overlaps": [
     {"source": "file", "file_offset": 8192, "file_offset_hex": "0x2000",
      "segment": {"index": 1, "name": null, "start_hex": "0x401000", "size": 16,
                  "file_offset": 8192, "file_size": 16, "permissions": "r-x"}}]}]
```

A listing stops at the end of **mapped memory**, whatever length was asked for.
The load image answers a read that starts on a mapped address for its whole
length, zero-filling anything the segments do not cover, so a window that runs
off the end of the code used to decode that fill: on a crackme whose executable
segment stops at `0x080d1904`, `unlace disassemble 0x80d18b0 --count 30` listed
eight `ADD byte ptr [EAX],AL` rows out of bytes that are not in the file, while
`unlace disassemble 0x80d190b` — an address in the same unmapped gap — correctly
refused. Both now agree: the listing clips to the mapped run holding the start,
an instruction that would straddle the end lists as `.byte`, and the stop is on
**stderr** and in `notes`, with the next mapped address to resume from.

```
$ unlace disassemble ./keygenme 0x80d18b0 --addr --count 30
note: the listing stops at 0x80d1904, where the segment holding 0x80d18b0 ends --
the bytes above it are not in the image, and the next mapped address is 0x80d2f50
```

A listing whose length nobody asked for is capped at 1024 instructions, flagged
`truncated` and marked in the header. The extent is only an upper bound — clipped
at the next discovered entry or the end of the CODE section — so where discovery
is thin one "function" can run to the end of `.text` (`main` in one unpacked
crackme clips to 19,106 instructions). On a DOS program, whose code range holds its
data too, the listing stops where the function's flow ends and says so:

```
$ unlace disassemble dazzle.exe sub_3a856
note: sub_3a856 ends at 0x3a872, after the last instruction its flow reaches; its flow reaches none of the 12146 bytes from there to 0x3d7e4 (the range 0x3a872-0x3d7e4 lists them)
# 13 instructions at sub_3a856 @ 0x3a856 (0x3a856..0x3a872, 28 bytes)
```

An explicit `--count`, `--bytes` or range is honored however long.

This is a query, not an engine change, and it reinvents nothing: the binary is
loaded once through the same in-process seam `decomp_all` uses
(`bootstrap_from_object` → `commit_pending_analysis`), and every row comes from
`Translate::print_assembly` — the seam the console's own `disassemble` command
(`IfcPrintdisasm`) already prints
through. Nothing is committed into the engine, nothing is decompiled, and no
emitted C changes. Verified against `objdump -d`: 19,368 instructions across four
binaries — a 32-bit x86 ELF, an x86-64 ELF, a stripped x86-64 PIE and an x86-64
PE — byte-identical at every address, with the same instruction boundaries.

A window the caller bounded — `--count`, `--bytes`, or an explicit `start-end`
range — does not pay for the program-wide function-discovery walk. That walk is
what `--mode` turns on for a whole-binary *decompilation*, and on a large image it
dominates: `auto` selects `fast` from 2 MiB up, whose retained discovery pass
decodes every executable byte, so listing 40 instructions of a 9.4 MB PE whose
`.text` is 99.4% of the file took 20.1 s, of which 40 instructions were 0.1 s.
Such a listing is answered from the load's own symbols instead (1.4 s, the same
bytes). The walk is not skipped, only deferred: when it is the only thing that can
answer — a name it invents (`sub_1190` on a stripped image), an address it alone
knows, a bare address in a data section whose view depends on there being an entry
— the command falls back to it and answers exactly as before. Naming `--option
listing` or `--option fast_funcdisc` yourself keeps your setting either way, and a
listing whose length came from the function extent always takes the full walk.

Exit codes follow the house contract: a listing is `0`; an unresolvable name or
an address with nothing mapped behind it is `1` with the reason on stderr (on a
packed image, run `unlace unpack` first — the original addresses do not exist until
you do); a malformed command line is `2` with the usage block.

## `unlace strings` — the string inventory

```bash
unlace strings ./a.out                                  # every literal, with the functions that use it
unlace strings ./crackme.exe --json                     # machine-readable
unlace strings ./a.out --filter '(?i)password|flag'     # regex over the text
unlace strings ./crackme.exe --encoding utf16           # wide Windows literals
unlace strings ./crackme --encoding utf8                # literals opening with a non-ASCII character
unlace strings ./a.out --section .rodata --min-length 8
unlace strings ./bundle --termination nul               # only the char[N] literals
unlace strings ./malware --stack                        # plus strings built on the stack
```

The triage query: what text is in this binary, where does it live, and — the part
`strings(1)` cannot answer — **which function uses it**. Finding the prompt is
never the goal; opening the routine that prints it is, and that hop is one
command here because unlace already has both halves.

The rows come from the analyzer tier's own matcher, not a second scanner
(`unlace-analysis/src/analyzers/strings/`, the port of Ghidra's `StringsAnalyzer`),
over the address set that pass scans; under `--termination nul` a row here is
exactly a `char[N]` literal `unlace decompile` prints, at the same address. The
reference columns come from the same index behind `unlace xrefs`
(`unlace-analysis/src/listing/xrefs.rs`). Nothing is committed into the engine and
no emitted C changes.

| Column | What |
|---|---|
| `address` / `address_hex` | The **virtual** address of the first character byte — not a file offset, so it pastes straight into `unlace decompile --addr` or `unlace xrefs --to`. |
| `text` | The literal, terminator excluded. TAB/CR/LF are escaped in the text surface so a row stays one line; `--json` carries them verbatim. |
| `length` | Visible characters (code units for a UTF-16 row). `byte_length` is what it occupies, terminator included. |
| `encoding` | `ascii`, `utf8` or `utf16` — which reading found it. A row is `utf8` only when it actually holds a multi-byte sequence. |
| `nul_terminated` | The run ended at a NUL, so it is a C string and not merely printable text. Always `true` under `--termination nul`. |
| `section` | The section it lives in, `null` on an image scanned by segment. |
| `xrefs_count` | How many references land anywhere in the literal's extent, so `lea rax,[fmt+4]` still counts as a use. |
| `functions` | The functions those references come from, `{name, address, address_hex}` each. |

### Flags

`--encoding ascii\|utf8\|utf16\|all` (default `ascii`). `ascii` is the analyzer's
own 1-byte width. **`utf16` is not a convenience** — a UTF-16LE literal read at
1-byte width ends at the NUL after its first character, which is exactly why a
wide Windows API argument renders as `LoadLibraryW("n")` instead of
`L"ntdll.dll"`. The 2-byte matcher mirrors the 1-byte one exactly (same character
recognizer, same require-NUL-end rule, same minimum), over units on even
addresses. Scope is UTF-16**LE** whose units are in the 1-byte charset — the
Windows-API case; a big-endian or non-Latin wide literal is not recovered.

`utf8` is the other reading of the **1-byte** width, not a third width. The
recognizer is ASCII, so a byte `>= 0x80` ends a run and a literal that opens with
a non-ASCII character is reported from the byte after its last multi-byte
sequence — an address nothing in the image refers to, so that row also comes back
with `xrefs_count 0` and no `functions` while `unlace xrefs --to` the literal's real
start answers one. `utf8` decodes well-formed sequences as characters, which puts
the row back on the address the code loads and lets the existing reference walk
fill the last two columns:

```
$ unlace strings ./no-standards --encoding all --json --filter magical      # before
  "address_hex": "0x200c", "text": ")/ so what was the magical keycombination? ",
  "length": 43, "encoding": "ascii", "xrefs_count": 0, "functions": []
$ unlace strings ./no-standards --encoding all --json --filter magical      # now
  "address_hex": "0x2000", "text": "＿φ( °-°)/ so what was the magical keycombination? ",
  "length": 50, "encoding": "utf8", "xrefs_count": 1, "functions": [{"name": "sub_1011", …}]
```

It is a superset of the ASCII reading rather than a rival to it — a continuation
byte is never in the 1-byte charset, so no decoded sequence can swallow a byte
the ASCII matcher would have taken, and an ill-formed sequence costs one byte and
the scan carries on. So `all` takes it *in place of* the ASCII reading (running
both would report the same text twice, once at a truncated address), a row with
no multi-byte content is still reported as `ascii`, and an image with no
multi-byte content reads identically under `ascii` and `utf8`. `--min-length`
counts characters, so a 5-character kaomoji in 12 bytes is 5. Overlong encodings,
surrogates, out-of-range lead bytes and control characters are all declined, so
none of them joins two neighbouring runs into one.

`--termination nul|any` (default `any`). Ghidra's `requireNullEnd` takes only a
run closed by a NUL, because the markup it plants is a `char[N]` and nothing else
describes one. As a report that rule loses whole regions: a length-prefixed name
table — `\x0cout.js\x06std\x12_0x8ec6b3`, the shape a bundled JS or bytecode
payload carries — holds no NUL at all, so
`--section .rodata --filter '_0x|out.js'` over a 977 KB Node bundle answered
`count 0` where `strings -a` read 635 names. The default is therefore `strings(1)`'s
rule over unlace's address set, and `nul` restores the pass-faithful view. Both
report `nul_terminated` per row, so a C literal stays distinguishable from a
printable fragment, and both report the policy in the `termination` field and the
text header.

The cost is the same one `strings(1)` pays: a printable run inside code is
usually instruction bytes. On a 1 MB x86-64 image the relaxed scan reports 5,138
rows against 1,776 — 2,565 of the additions are in `.text`. `--section` and
`--filter` narrow it; `--termination nul` removes it entirely.

`--min-length N` (default `5`, the analyzer's own `minStringLength`).

`--filter REGEX` matches anywhere in the text. The flavor is
`. * + ? | () [] {n,m} ^ $`, the `\d \w \s` shorthands and their negations,
backslash escapes, and a leading `(?i)` for case-insensitive matching; groups are
always non-capturing. Anything outside that — a lookaround, `\b`, `\xNN` — is a
command-line error (exit `2`), never silently reinterpreted into a different
pattern. Backtracking is budgeted: a pathological
pattern reports those rows as non-matching with a warning on stderr rather than
hanging.

`--section NAME` restricts the scan to one section; the leading `.` is optional
(`--section rdata` finds `.rdata`). A section the image does not have is exit `1`
naming the ones it does.

`--no-xrefs` skips the reference walk — the expensive half, since it loads and
lifts the program. Rows still carry text, address, and section; `xrefs_count` is
`0` and `functions` empty.

`--stack` also reports the strings functions **build** with constant stores —
FLOSS's stack strings, which no section holds. It decompiles every defined
function with `--option stackstring on` (06-variables, "Strings built in the
frame"; 03, "Strings stored through a pointer") and lists each string copy the
decompile prints: the address of its first store, the text, and the function.
Every row then carries a `kind` column after the address (`kind` in the JSON):
`static` for a literal in the image, `stack` for a frame buffer, `stored` for
memory through a pointer, `global` for a global character array. `--min-length`,
`--filter` and `--encoding` select among them as among the literals (a UTF-16
build is `utf16`, a UTF-32 one `utf32`, reported under `--encoding all`);
`--section` leaves them out. The cost is a whole-binary decompile.

```
$ unlace strings ./test-decode-local-stackstrings --stack --no-xrefs | grep -v static
0x40055a	stack	ascii	11	-	1	main	hello world
0x400581	stack	ascii	13	-	1	main	goodbye world
```

Plus the shared `--json`, `--mode`, `--option N V`, `--slice`, `--target`,
`--sleighpath`.

### Output

```
# 8 strings in ./SCORPiON.exe (ascii, min length 5, termination any, scanned by sections)
0x416030	ascii	15	.data	1	sub_401160	Correct serial!
0x41605c	ascii	16	.data	1	sub_401160	E24546F5F6B39F59
0x41613c	ascii	14	.data	1	sub_401350	%[^-]-%[^-]-%s
```

A `#` header naming the query, then one tab-separated row per string: address,
encoding, length, section, reference count, referencing functions, text. Text is
last because it is the only unbounded column.

```json
{"binary": "...", "encoding": "ascii", "min_length": 5, "filter": null, "section": null,
 "termination": "any", "scanned": "sections", "xrefs": true, "stack": false, "count": N,
 "strings": [{"address","address_hex","text","length","byte_length","nul_terminated",
              "encoding","section","xrefs_count",
              "functions": [{"name","address","address_hex"}]}]}
```

### What it deliberately does not report

The scan covers the **loaded and initialized** address set — the allocated,
file-backed sections, which is Ghidra's `getLoadedAndInitializedAddressSet`. So
`.strtab`/`.symtab` symbol names and `.comment` are absent whatever
`--termination` says: those are not in the image the program runs, and the ones
that name something are already in `unlace functions`. That is the narrowing
against `strings -a`, which reads the whole file.

An image with no usable section table — a UPX-packed ELF keeps its program
headers and nothing else — falls back to its `PT_LOAD` segments, and the
`scanned` field says which set was walked (`sections` or `segments`). On a packed
image the answer is the packer's own data; unpack first and ask again:

```bash
unlace unpack ./packed -o ./unpacked && unlace strings ./unpacked --filter '(?i)flag'
```

A binary with no strings is exit `0` with `count: 0` — an answer, not a failure.
An unreadable or unparseable binary, or an unknown `--section`, is exit `1` with
the reason on stderr; a malformed command line is exit `2` with the usage block.

### Computed strings: `--decoded`

```bash
unlace strings ./dropper --decoded                          # strings decoders write, values functions return
unlace strings ./App --decoded --function 'Mod.Kind.serialized()' --json
unlace strings ./App --decoded --max-steps 20000000         # bound a large image
```

The inventory reads the text an image holds. `--decoded` reports the text a
program **computes**, by running its own p-code on a bounded emulator (the FLOSS
idea, with no CPU emulator dependency): the bytes a decoding loop (XOR, add,
subtract, rotate, table lookup) writes when its callers run it with the buffer,
length and key they pass, and the strings functions return — a Swift `String`
built from `MOVZ`/`MOVK` immediates, a C `char *` into a decoded buffer, a
`(ptr, len)` pair. A function whose first argument selects the result (a Swift
enum's tag, a C `switch`) is run once per value, so `serialized()` answers per
case. Calls into the image are followed; calls to imports are answered by small
models (`memcpy`, `memset`, `strlen`, `strcpy`, `malloc`, retain/release, Swift
`String.uppercased()`/`lowercased()`) or return unknown values. Runs on x86,
x86-64, AArch64, ARM and RISC-V images.

```
# 5 computed strings in ./emustr_x86_64 (2 returned, 3 decoded; 12 functions, 3 decoders, 18 runs, 21260 steps)
returned	get_url@0x12d0	-	0x1088	image	c	http://c2.example.net/gate.php
returned	get_key@0x1320	-	0x1095	heap	c	Software\\Microsoft\\Windows\\Run
decoded	xor_decode@0x11c0	-	0x1088,0x1307	image	memory	http://c2.example.net/gate.php
decoded	sub_1260@0x1260	-	0x1095,0x1341	heap	memory	Software\\Microsoft\\Windows\\Run
decoded	unscramble@0x12a0	-	0x10a9,0x12bd	image	memory	cmd.exe /c whoami
```

Columns: kind (`returned` or `decoded`), the function (the one returning the
string, or the decoder that wrote it), the first-argument values that produce it
(`-` when it takes none; consecutive values as `a-b`), call sites (of the
returning function; for a decoded string the call in each root function that led
to the decoder), where the text lives (`register` for a small Swift string held in
its two words, `image`, `stack` or `heap`), its representation (`swift`, `c`,
`ptr-len`, `memory`) and the text.

| Flag | Default | What |
|---|---|---|
| `--function NAME\|0xADDR` | all | Scan these functions only (repeatable): the fast path on a large image. Call sites elsewhere are not collected. |
| `--max-steps N` | 50000000 | Instructions the whole scan may execute; the header says when it ran out. |
| `--run-steps N` | 20000 | Instructions one run may execute. |
| `--max-tag N` | 255 | The largest selector value tried. |
| `--include-static` | off | Also report returned strings already in the image as they are (a function returning a literal). |

`--min-length` (default 5) and `--filter` apply to the recovered text. A selector
past an enum's last case is not known to be invalid: a Swift switch with a
default arm answers the default's string for every larger value (shown as a
range). Swift does not bound-check a jump table either; on AArch64 a value whose
table jump lands in the middle of a case ends the enumeration, so its half-and-half
register contents are not reported. Everything is bounded by instruction counts, never by time, so the output is
deterministic.

`--json`: `{binary, count, returned, decoded, functions, decoders: [{name,address,
address_hex}], runs, steps, exhausted, strings: [{kind, text, function, args, roots,
call_sites, location, storage, representation, static}]}`.

## `unlace crypto` — the crypto-constant inventory

```bash
unlace crypto ./crackme.exe                             # every recognized constant, with the functions that use it
unlace crypto ./crackme.exe --json                      # machine-readable
unlace crypto ./crackme.exe --algorithm aes             # keep rows whose algorithm contains "aes"
unlace crypto ./crackme.exe --section .rdata --no-xrefs # one section, no reference walk
```

findcrypt's question: which well-known cipher and hash constants does this image
carry, where, and **which function uses them**. The scan is a byte-signature
search over the same loaded, initialized sections `unlace strings` walks (segments
on an image with no section table); the owners come from the same reference index
behind `unlace strings` and `unlace xrefs`. Nothing is committed, so no emitted C
changes. Load flags (`--mode`, `--option`, `--isa`, `--slice`, `--target`,
`--sleighpath`) are those of `unlace strings`.

Three kinds of row:

| `kind` | What | Where it is looked for |
|---|---|---|
| `table` | AES S-box, inverse S-box, Te0–Te3, Td0–Td3, rcon; DES S1, IP, PC-1; MD5 T; SHA-1 IV; MD5/SHA-1 A..D; SHA-224/256/384/512 IV; SHA-256/512 K; CRC-32 (reflected `0xEDB88320` and normal `0x04C11DB7`) and CRC-32C tables; Blowfish P-array and the first 16 words of each S-box; ChaCha/Salsa20 `"expand 32-byte k"` / `"expand 16-byte k"` | every section, at every byte offset, as bytes (`u8`), bytes widened to 32-bit words (`u8->u32le`/`be`), 32/64-bit words in either byte order (`u32le`, `u64be`, ...), and a 64-bit table as hi/lo 32-bit pairs (`u32x2le`/`be`) |
| `immediate` | TEA/XTEA delta `0x9E3779B9` (also RC5/RC6 Q32), `0x61C88647`, `0xC6EF3720`; RC5/RC6 P32; CRC-32/CRC-32C polynomials; SHA-1 K0–K3; the first word of the MD5/SHA-1/SHA-2 IVs, MD5 T[0], SHA-256/512 K[0]; ChaCha `"expa"` | executable sections only, in the image's own byte order |
| `alphabet` | a Base64 alphabet: a printable run of exactly 64 distinct characters (or 65 ending in a `=` pad), at least 48 alphanumeric; `name` says `standard`, `URL-safe` or `custom` and `text` carries it | every section |

SHA-256's IV is also BLAKE2s's and SHA-512's is BLAKE2b's, so those rows say
`SHA-256/BLAKE2s` / `SHA-512/BLAKE2b`. A match wholly inside a longer one is
dropped: the SHA-1 IV is one row, not also the MD5 state it begins with, and
the first word of a table is not also reported as an immediate.

A `table` or `alphabet` row names every function with a reference into any byte
of it (`xrefs_count` counts those references). An `immediate` row names the
function whose decoded instruction encodes it, or, for a literal-pool word that
is loaded by reference, the functions that load it. An immediate built from
several instructions (ARM64 `movz`/`movk`, MIPS `lui`/`ori`) has no contiguous
bytes and is not found.

### Output

```
# 6 crypto constants in ./cryptoconst_x86_64 (scanned by sections)
0x401184	TEA/XTEA	negated delta 0x61C88647	immediate	u32le	4	.text	0	tea_encrypt
0x4011bb	TEA	decrypt sum 0xC6EF3720 (32 * delta)	immediate	u32le	4	.text	0	tea_encrypt
0x4011f8	CRC-32	polynomial 0xEDB88320 (reflected)	immediate	u32le	4	.text	0	crc32_update
0x402020	Base64	alphabet (custom) ZYXWVUTSRQPONMLKJIHGFEDCBAzyxwvutsrqponmlkjihgfedcba9876543210+/	alphabet	text	64	.rodata	1	b64_char
0x402080	SHA-256	round constants K	table	u32le	256	.rodata	1	sha256_round
0x402180	AES	S-box	table	u8	256	.rodata	1	sub_bytes
```

A `#` header, then one tab-separated row per constant: address, algorithm, name,
kind, layout, byte length, section, reference count, functions.

```json
{"binary": "...", "algorithm": null, "section": null, "scanned": "sections",
 "xrefs": true, "count": N,
 "constants": [{"address","address_hex","algorithm","name","kind","layout",
                "byte_length","section","text","xrefs_count",
                "functions": [{"name","address","address_hex"}]}]}
```

A binary with no recognized constant is exit `0` with `count: 0`. An unreadable
or unparseable binary, or an unknown `--section`, is exit `1` with the reason on
stderr; a malformed command line is exit `2` with the usage block.

## `unlace blobs` — the embedded-file inventory

```bash
unlace blobs ./firmware.elf                      # every embedded image and archive, with the functions that reference it
unlace blobs ./firmware.elf --json               # machine-readable
unlace blobs ./firmware.elf --extract out/       # also write each file to out/<kind>_<address>.<ext>
unlace blobs ./firmware.elf --kind png,zip --section .rodata --no-xrefs
```

Lists the whole image and archive files stored in the binary's mapped sections:
a logo, an icon set, a packed resource, a dropper's payload. Each row has the
file's address, kind, exact length and section, and the functions that
reference any byte of it, from the reference index `unlace strings` and
`unlace xrefs` use. The image is not modified.

A candidate is a magic number. It is listed only when its container structure
walks to its end, which is also what gives the exact length:

| `kind` | listed when |
|---|---|
| `png` | every chunk from `IHDR` to `IEND` has a matching CRC-32 and an `IDAT` is present |
| `jpeg` | the marker segments reach `EOI` after a frame header and a scan |
| `gif` | the block stream reaches the trailer after at least one image |
| `bmp` | the header's file size equals the pixel array the DIB header describes |
| `ico` | the directory's images follow it back to back and each is a PNG or a DIB |
| `zip` | the end-of-central-directory record's directory names a local header for every entry |
| `gzip` | the deflate stream inflates to the trailer's CRC-32 and length |
| `xz` | the stream footer and index CRC-32s match and the index sums to the blocks |
| `zstd` | the frame's blocks reach the last block inside their size limits |

No image is decoded. A truncated file (a PNG with no `IEND`) is not listed. A
file stored inside a listed one (a PNG in a zip or an ICO) is not listed
separately. A zip is located from its end record, so a self-extracting stub in
front of it is not part of the row; a zip64 archive is not listed. A zstd frame
of only raw blocks with no declared content size is not listed. The scan's work
is capped at sixteen times the section size, so a hostile image built to make
every candidate walk far ends the scan early with the rows found so far.

`--extract DIR` creates `DIR` and writes each listed file as
`<kind>_<address>.<ext>` (`png_3c0.png`, `jpeg_440.jpg`, `gzip_6c0.gz`); the
row's `file` field names it. `--kind` keeps the named kinds, comma-separated.
`--section` scans one section (with or without its leading dot). `--no-xrefs`
skips the reference walk (`xrefs_count` 0, no functions) and needs no processor
spec.

`unlace decompile` names the same files: each is a `<kind>_<address>` data symbol
typed `unsigned char[length]` unless a symbol already covers the address
(`--option blobs off` turns that off).

### Output

```
# 5 embedded blobs in ./embedded_blobs_x86_64.so (scanned by sections)
0x3c0	png	69	.rodata	1	get_logo
0x410	gif	47	.rodata	1	get_icon
0x440	jpeg	331	.rodata	1	get_photo
0x590	zip	297	.rodata	1	get_archive
0x6c0	gzip	86	.rodata	1	get_packed
```

A `#` header, then one tab-separated row per file: address, kind, length,
section, reference count, functions, and the extracted path under `--extract`.

```json
{"binary": "...", "section": null, "scanned": "sections", "xrefs": true, "count": N,
 "blobs": [{"address","address_hex","kind","length","section","file","xrefs_count",
            "functions": [{"name","address","address_hex"}]}]}
```

A binary with no embedded file is exit `0` with `count: 0`. An unreadable or
unparseable binary, an unknown `--section`, or an `--extract` directory that
cannot be written is exit `1` with the reason on stderr; a malformed command
line is exit `2` with the usage block.

## `unlace proto` — embedded Protocol Buffers schemas

```bash
unlace proto ./app                     # every schema found, with the functions that reference it
unlace proto ./app --json              # machine-readable, with messages, fields, enums and services
unlace proto ./app -o schemas/         # also write each file as .proto source under schemas/
unlace proto ./service_pb2.pyc --no-xrefs
```

Recovers the `.proto` schemas a program was built from, the way pbtk and
protodump do. Most protobuf runtimes keep each `.proto` file's
`FileDescriptorProto` serialized in the image: C++ (`descriptor_table_protodef_*`,
often in a `protodesc_cold` section), Go (`file_*_proto_rawDesc`, or gzipped
`fileDescriptor_*` in golang/protobuf before 1.4 and gogo), Python
(`AddSerializedFile`). A descriptor is found by its first field, the file name
ending in `.proto`, and kept only when the bytes after it decode as
`descriptor.proto` (a decoder built into unlace; protoc is not needed). It
ends at the first field that is not a `FileDescriptorProto` field, does not
decode, or comes before the field ahead of it, since protoc writes fields in
number order.

Runtimes that keep no descriptor still keep names, and those are reported as
partial schemas:

| kind | what it is | what it recovers |
|---|---|---|
| `file` / `file-gzip` | a serialized `FileDescriptorProto` | everything: messages, fields with numbers, types and labels, nested types, maps, oneofs, enums, services, extensions, reserved ranges, the common file options |
| `namemap` | a SwiftProtobuf 1.30+ `_NameMap(bytecode:)` program | field or enum-case numbers and names, JSON names, aliases, reserved names and ranges; no types. Read only from an image that defines or imports `_NameMap.init(bytecode:)` |
| `objc` | an Objective-C `GPBMessageFieldDescription` table (64-bit Mach-O) | ivar names, numbers, types, labels, map key types, message classes; tables of two or more fields |
| `grpc` | a NUL-terminated `/package.Service/Method` string | service and method names |

Each row names the functions that reference it. A C++ descriptor is reached
through its `descriptor_table_*` struct, not from code, so a descriptor also
lists the data words that point at it (`data_refs`, with the symbol holding
each) and counts the code references to those symbols as its own. A Swift
name map's `owner` is the Swift type it belongs to, from the
`_ProtoNameProviding` witness or `_protobuf_nameMap` accessor that reaches the
referencing code (up to three references away, so a stripped one-time
initializer still names its type). An Objective-C table's `owner` is the
class whose `+descriptor` references it.

`-o DIR` writes each descriptor at its own path under `DIR`
(`DIR/google/protobuf/timestamp.proto`), headed by a comment naming the
address and the referencing functions; protoc compiles the output back to the
same descriptor. A name found twice with different contents gets
`.0x<address>` appended. The partial schemas go to `DIR/recovered.proto`:
Swift name maps nested by their type path with fields typed `unknown`,
Objective-C tables as messages, gRPC paths as services; it is a reading aid,
not protoc input. A file that is not an object (a `.pyc`, a `_pb2.py`, a raw
dump) is scanned whole with no references; `--section` scans one section and
`--no-xrefs` skips the reference walk.

Not read: Java and Android descriptors (`descriptorData`, stored as modified
UTF-8 strings split across constants), the dictionary-literal name maps of
SwiftProtobuf before 1.30 (built in code), nanopb and prost (they keep no
names).

### Output

```
# 2 descriptor files, 2 Swift name maps, 0 Objective-C field tables, 3 gRPC methods in protobuf_schemas_x86_64.so (scanned by sections)
file	0x4a0	972	.rodata	shop.proto	demo.shop	proto3	messages=4 enums=2 services=1	add_descriptors
file	0x870	264	.rodata	legacy.proto	demo.legacy	proto2	messages=2 enums=0 services=0	legacy_descriptor
namemap	0x981	93	.rodata	message	-	1=sku,2=price_cents,3=tags,4=stock,5=note,6=percent,7=fixed_cents,8=kind,9=added,10=size	item_name_map_bytecode
namemap	0x9e1	41	.rodata	enum	-	0=KIND_UNSPECIFIED,1=KIND_BOOK,2=KIND_TOY	kind_name_map_bytecode
grpc	0xa0b	23	.rodata	/demo.shop.Shop/GetItem	shop_get_item_path
grpc	0xa5f	22	.rodata	/demo.shop.Shop/Upload	shop_upload_path
grpc	0xa76	21	.rodata	/demo.shop.Shop/Watch	shop_watch_path
```

A `#` header, then one tab-separated row per finding: kind, address, length,
section, then for `file` the name, package, syntax, counts and functions; for
`namemap` the kind, owner, `number=name` list and functions; for `objc` the
owner, `number=name:type` list and functions; for `grpc` the path and
functions. Under `-o`, a `file` row ends with the path written.

```json
{"binary": "...", "section": null, "scanned": "sections", "xrefs": true,
 "counts": {"files", "name_maps", "objc_tables", "grpc_methods"}, "recovered": null,
 "files": [{"name", "package", "syntax", "dependencies", "encoding", "address", "address_hex",
            "length", "section", "xrefs_count", "functions", "data_refs": [{"slot", "slot_hex", "symbol"}],
            "output", "messages": [{"name", "fields": [{"name", "number", "label", "type", "type_name"}]}],
            "enums": [{"name", "values": [{"name", "number"}]}],
            "services": [{"name", "methods": [{"name", "input_type", "output_type",
                                               "client_streaming", "server_streaming"}]}]}],
 "name_maps": [{"address", ..., "kind", "owner", "entries": [{"number", "name", "json_name"}],
                "reserved_names", "reserved_ranges"}],
 "objc_tables": [{"address", ..., "owner", "stride",
                  "fields": [{"name", "number", "type", "label", "map_key", "class"}]}],
 "grpc_methods": [{"address", ..., "path", "package", "service", "method"}]}
```

Message and enum names in `files` are fully qualified. A binary with no schema
is exit `0` with every count `0`. An unreadable binary, an unknown
`--section`, or an `-o` directory that cannot be written is exit `1` with the
reason on stderr; a malformed command line is exit `2` with the usage block.

## `unlace sbom` — a software bill of materials

```bash
unlace sbom ./app                                  # one line per component
unlace sbom ./app --json                           # CycloneDX 1.5 JSON
unlace sbom ./app --json --format spdx             # SPDX 2.3 JSON
unlace sbom ./app.dylib --slice arm64 -o app.cdx.json
```

Lists the components a binary records about itself, read straight off the
image (no load into the engine, no processor spec):

| `kind` | found from |
|---|---|
| `shared-library` | ELF `DT_NEEDED` (with `unlace:requires`, the highest `.gnu.version_r` version needed, e.g. `GLIBC_2.34`); Mach-O `LC_LOAD_DYLIB`, `LC_LOAD_WEAK_DYLIB`, `LC_REEXPORT_DYLIB`, `LC_LAZY_LOAD_DYLIB`, `LC_LOAD_UPWARD_DYLIB` (current version as the version, compatibility version as a property); PE imports |
| `go-module` | the Go build info's `dep` lines (go1.18+ inline form), a `=>` replacement taking the dependency's place (`unlace:go-replaces` keeps the original), `unlace:go-sum` the module hash |
| `rust-crate` | cargo-auditable's `.dep-v0` section, and the registry source paths panics and debug info carry (`.../registry/src/<index>/<crate>-<version>/...`) |
| `embedded` | version banners of libraries linked in: OpenSSL, LibreSSL, BoringSSL, Mbed TLS, wolfSSL, zlib, libpng, libjpeg-turbo, libcurl, glibc, BusyBox, Lua, expat, OpenSSH, Dropbear, SQLite, PCRE2, liblzma, libxml2 |

The binary itself is the document's subject: its SHA-256, format,
architecture, role (`application`, or `library` for a shared object), entry,
detected compiler, build identity (ELF build-id, Mach-O UUID, install name and
source version, PE CodeView GUID/age/PDB path, Go build settings), toolchain
records (ELF `.comment`, Go toolchain version, Mach-O `LC_BUILD_VERSION`
platform, SDK and tools) and PE version-resource strings (`ProductName`,
`FileVersion`, ..., plus the fixed file and product versions). Its version is
the Go main module's or cargo-auditable root package's, else the PE
`ProductVersion` or `FileVersion`; its purl is the module's.

A component seen by two readers (a crate in both `.dep-v0` and a source path)
is listed once, with both evidences. Nothing is inferred from function bodies:
a statically linked library with no banner and no metadata is not listed.

### Output

```
# fauxware sha256=... format=elf arch=x86_64 role=application compiler=gcc
# toolchain GCC: (Ubuntu/Linaro 4.6.3-1ubuntu5) 4.6.3
# kind	name	version	evidence
shared-library	libc.so.6	-	DT_NEEDED
```

`--json` (or `-o FILE`, which writes it to the file) emits a CycloneDX 1.5
document, an object:

```json
{"bomFormat": "CycloneDX", "specVersion": "1.5", "serialNumber": "urn:uuid:...", "version": 1,
 "metadata": {"timestamp", "tools": {"components": [{"type","name":"unlace","version"}]},
              "component": {"type","bom-ref":"binary","name","version"?,"purl"?,
                            "hashes": [{"alg":"SHA-256","content"}], "properties": [{"name","value"}]}},
 "components": [{"type":"library","bom-ref","name","version"?,"purl"?,"scope":"required",
                 "properties": [{"name":"unlace:kind"},{"name":"unlace:evidence"},...]}],
 "dependencies": [{"ref":"binary","dependsOn":[bom-ref...]}]}
```

`--format spdx` emits SPDX 2.3: `{spdxVersion,dataLicense,SPDXID,name,documentNamespace,
creationInfo,packages,relationships}`, the binary as `SPDXRef-Binary` (with its
SHA256 checksum), each component a package with a `purl` external reference,
related to the binary by `DEPENDS_ON` (a shared library) or `CONTAINS`
(linked in). Properties go to each package's `comment` as `name=value` lines.

Purls: `pkg:cargo/<name>@<version>`, `pkg:golang/<module path>@<version>`,
`pkg:generic/<name>@<version>` for a banner; a shared library has none. The
serial number is derived from the file's SHA-256, so one binary always gets the
same one. The timestamp is the current time, or `SOURCE_DATE_EPOCH` when set.
A fat Mach-O is read at the `--slice` it selects (`--slice`, below); the
document hashes the whole file and records the slice's own hash as
`unlace:image-sha256`.

An unreadable or unparseable binary is exit `1` with the reason on stderr; a
malformed command line (an unknown `--format`) is exit `2` with the usage block.

## `unlace swift` — the Swift types an image declares

```sh
unlace swift <binary> [--json] [--type REGEX] [--codable] [--summary] [--slice ARCH]
```

Lists every struct, class and enum the image's Swift reflection metadata describes
(`__swift5_types`, `__swift5_types2`, `__swift5_fieldmd`, `__swift5_proto` on a Mach-O; the
`swift5_*` sections on an ELF), read from the image alone: no decompile, no option, about a
second on a 160 MB app. For each type:

- its dotted name (`SessionServiceInterface.SessionElementType`; a Clang-imported type by its ABI
  name, `__C.UIActivityType`, with its Swift name beside it when they differ; a type declared in
  an extension under the extended type, `__C.NSBundle.Assets`), its kind, its descriptor address,
  whether it is generic, and a class's superclass;
- a struct's or class's stored properties in declaration order: `let`/`var`, name, demangled
  type (`Swift.String?`, `[Swift.String : Any]`, `__C.NSNumber?`), and the byte offset when the
  type's metadata is laid out statically (a generic or runtime-initialized type has none);
- an enum's cases in tag order, the value the runtime gives each (payload cases first), with the
  payload type of a payload case (`case win(score: Swift.Int)  // 0`) and `indirect` marked;
- the protocols the image says it conforms to;
- for a type with a nested `CodingKeys` enum, its JSON keys (the case names). When `CodingKeys`
  has a raw type (`enum CodingKeys: String, CodingKey`) the line says a case may rename its key:
  `case alpha = "a_l_p_h_a"` is only in the code of its `rawValue` getter.

```text
struct reflfix.SessionEndRequest : Swift.Decodable, Swift.Encodable  // descriptor 0x1000089c0
    var clientActivityUuid: Swift.String  // +0x0
    var chessMatchEndState: Swift.String?  // +0x10
    var xpGained: Swift.Int  // +0x20
    var elements: [Swift.String]  // +0x28
    coding keys: clientActivityUuid, chessMatchEndState, xpGained, elements
enum reflfix.Outcome  // descriptor 0x100008988
    case win(score: Swift.Int)  // 0
    case loss(reason: Swift.String)  // 1
    case draw  // 2
    case abandoned  // 3
```

The last line counts what is listed: `N types (S structs, C classes, E enums), F stored
properties, K enum cases, J with CodingKeys (K keys), P conformances`. `--type REGEX` keeps the
types whose dotted name matches, `--codable` those with CodingKeys, `--summary` prints the count
line alone. `--json` is
`{binary, counts:{types, structs, classes, enums, fields, cases, coding_keys, keys, conformances},
types:[{name, kind, descriptor, generic, swift_name?, superclass?, metadata?,
fields?:[{name, type, var, offset?}], cases?:[{tag, name, payload?, indirect?}], protocols?,
coding_keys?:{enum, keys, raw_values}}], foreign_conformances:[{type, protocol}]}`
(`foreign_conformances` lists the conformances of imported and Objective-C types; `--summary`
leaves out both arrays' rows). An image without Swift metadata lists nothing.

The same metadata reaches decompiled code under `swiftmetadata`/`swifttypes`: a payload-less
enum is a C enum of its cases, so a `switch` over one, or a comparison with one, prints case
names (`switch(self) { case meaningGuess:`), and a struct's or class's `self` points at its
layout, so a property read prints `self->name`.

## `unlace identify-packer` — ranked packer classification with evidence

```sh
unlace identify-packer ./app              # text report
unlace identify-packer ./app --json       # one JSON object
```

A read-only, deterministic classifier. It names a packer when a section carries a known packer's section name (UPX, ASPack, Themida/WinLicense, MPRESS, Enigma, VMProtect, PEtite, FSG, NsPack, MEW), then ranks hypotheses from per-section Shannon entropy (7.0 bits/byte or more reads as compressed or encrypted), executable high-entropy sections, and whether the entry point lies in a writable section or outside `.text`/`__text`. The report lists every section with its entropy and access bits, the unsupported recovery steps, and the next commands to run. `unlace unpack` does the actual UPX, NEOLite and PKLITE unpacking.

The report also counts a PE image's TLS callbacks (each one adds a hypothesis: they are a common unpack-stub or anti-debug hook). A Mach-O section is writable when its segment's initial protection grants write. Nothing is unpacked or executed.

The report ends with an LLM-ready goal prompt: a self-contained summary of the packer signature, the ranked hypotheses and the unsupported steps, with the goal and a rule not to execute the sample. `--json` carries it as `llm_goal_prompt`.

## `unlace unpack` — statically unpack a UPX-, NEOLite- or PKLITE-packed executable

```bash
unlace unpack ./packed                                   # writes ./packed.unpacked
unlace unpack ./packed -o snake.bin --json
unlace unpack ./stripped --raw-lzma 0x1403ea000:0x14053e47c -o payload.bin --json
```

The first move on a packed binary, and the only one that helps: every other unlace
surface is honestly useless on one. A UPX-packed file contains a loader stub and a
compressed blob, so `unlace functions` finds nothing, and decompiling the entry point
gives you the decompressor. `unlace unpack` reconstructs the original image so the rest
of the CLI has a program to work on — on the witness that filed this gap, `unlace
functions` goes from `count: 0` to 70, `main` included.

Three packers are recognized, and which one is decided before anything is decoded,
so the answer on a file that is none of them is unchanged. A **NEOLite** image
announces itself with a `.NEOpack` section that owns the entry point; a **PKLITE**
DOS program with its decompressor stub at the DOS entry point (a PE, NE, LE or LX
program whose DOS stub is one is not); everything else goes to the UPX arm, whose
`no UPX PackHeader found` is still what an unpacked file gets.

It runs **in-process**, with no external tooling: `upx -d` cannot be assumed present
wherever a release `unlace` runs, and handing a hostile binary to a packer to look at it
is not a thing an analyzer should do. The UCL NRV2B / NRV2D / NRV2E decompressors, the
LZMA1 decoder and the branch-target filters are reimplemented in
`unlace-analysis/src/upx/`.

Default output is `<binary>.unpacked`, overwritten if it exists (the name is
unambiguously this command's own artifact, and a command that fails its second
invocation is worse than one that rewrites its own output). `--json` emits
`{binary,output,packer,loader_version,format,format_name,method,method_name,level,
filter,filter_hex,pack_header_offset,pack_header_offset_hex,packed_size,
compressed_size,unpacked_size,count,blocks:[{offset,offset_hex,u_len,c_len,method,
method_name,filter,filter_hex,stored}]}`, where `count` is the number of compressed
blocks consumed.

### PKLITE

```bash
unlace unpack ./DAZZLE.EXE -o dazzle.exe      # "packer": "pklite" with --json
```

PKLITE (PKWARE, 1990–96) compresses a DOS EXE or COM behind a decompressor stub.
The rebuilt EXE has the original MZ header, relocation table, load module, `CS:IP`,
`SS:SP` and allocation fields, plus any overlay; a COM comes back whole.

```text
unpacked DAZZLE.EXE -> dazzle.exe
  packer:      PKLITE 1.00 (header says 1.00/l)
  compression: large
  compressed:  73824 bytes at 0x300 (packed file 74730 bytes)
  load module: 189160 bytes, 58 relocations
  header:      original (PKLITE's copy at 0x50)
  entry:       1b58:0000, stack 2e68:0080
  alloc:       min 0x0042, max 0xffff paragraphs
  overlay:     7 bytes
  unpacked:    189679 bytes
```

Where the compressed data starts and how it was compressed are not in any header
field you can trust (the version word is often wrong), so they are read out of the
stub's own code. Covered: the 1990 betas, 1.00–1.15, 1.50–2.01 and the v1.20
in-house builds, small and large compression, extra compression (`-e`), scrambled
stubs, the Megalite and UN2PACK variants, and the PKLAXFIX startup patch. On 64
real PKLITE files from 1990s shareware archives, and on the file in issue #1288,
the output is byte-identical to deark's. Without `-e`, PKLITE keeps a copy of the
original header, and it is used when it agrees with the footer's registers and the
relocation count. Otherwise (`"header": "reconstructed"`) the header is rebuilt
from the footer: `MAXALLOC` is the packed file's, and `MINALLOC` is estimated from
the stub's free-memory check. Results that do not stop the unpack come back as
`warnings`, for example a program that checks the `PK` signature PKLITE writes into
its PSP, or a kept header that disagrees with the footer. A stub that matches no
known variant exits `1` naming the part (`unsupported PKLITE file: the copier
matches no known PKLITE copier`), and data that does not decode exits `1` with
`corrupt PKLITE file: …`. Neither writes a file.

`--json` emits `{binary,output,packer,container,reported_version,detected_version,
large,extra,v120,scrambled,compressed_offset,compressed_offset_hex,compressed_size,
load_module_size,relocations,header,header_copy_offset,entry,stack,min_alloc,
max_alloc,overlay_size,packed_size,unpacked_size,warnings}`. `container` is `exe` or
`com`. `extra` is `none`, `xor` (standard `-e`) or `complement`. `header` is
`original`, `reconstructed` or `none` (COM). `entry` and `stack` are `SEG:OFF` hex
strings.

### NEOLite

```bash
unlace unpack ./CryptoME.exe --json     # "packer": "neolite"
```

NEOLite (NeoWorx, ~1999) compresses each original section **in place** and appends
`.NEOpack`, the loader stub, and `.NEOdata`. The original section table survives
untouched, so every virtual address and virtual size still describes the original
image and nothing has to be inferred by running the stub — which is what the tester
who filed this had to do, in Unicorn. The codec is an LZX derivative (58 position
slots, three repeated offsets, `256 + slot * 8 + len_slot` main symbols) with
DEFLATE's length tables and code-length transmission; `unlace-analysis/src/neolite.rs`
decodes it.

Three things are restored beyond the bytes: the entry point moves off the stub to
the `push OEP; ret` operand the stub hands over with, the import data directory is
re-pointed at the program's own descriptor array (found in the recovered `.rdata`,
not the stub's decoy), and the section the entry point lands in gets its
`CNT_CODE | MEM_EXECUTE | MEM_READ` back — the packer rewrites every section to plain
read-write data, and a `.text` that does not say it is code is a section no
disassembler walks. A section the packer stored uncompressed — resources usually are
— is carried through as it stands and reported `"compressed": false`; it fails the
code-table validity test on its first block header, which is what keeps plaintext
out of the decoder.

`--json` emits `{binary,output,packer,entry,entry_hex,stub_entry,stub_entry_hex,
import_directory,packed_size,compressed_size,unpacked_size,count,sections:[{name,va,
va_hex,packed_size,unpacked_size,compressed}]}`, where `count` is the number of
sections that held a stream. On the witness (`CryptoME.exe`, 139,776 bytes) that is
3 sections and 447,488 bytes out, after which `unlace functions` goes from 0 to 387
with import names, and the recovered entry decompiles to the MSVC CRT startup.

Only 32-bit x86 PE32 images are rebuilt; a `.NEOpack` image with any other optional
header magic exits `1` naming it rather than rebuilding a layout nothing has been
checked against. The original imports come back but the packed image's own
`.NEOpack`/`.NEOdata` sections are kept, so the stub is still there to read.

**Coverage, and the failure contract.** Implemented: the ELF formats, `win32/pe` and
`win64/pe` (amd64 PE32+), methods 2–10 (NRV2B/NRV2D/NRV2E in their `_LE32`, `_LE16`
and `_8` bit layouts) and 14 (LZMA — what `upx --lzma` and `upx --best` write, and
what most recent packed binaries carry), and the x86 `cto`/`ctoj`/`ctok`/`ct32` and
ARM/AArch64 branch filters. A PE keeps its `PackHeader` in the header padding rather
than the tail, and its payload in one block followed by a trailer the unpacker
replays: the original PE header and section table, the import descriptors and names
UPX stripped out of the image, the base relocations it rebased and delta-coded, the
export directory it moved (every DLL's), and the resources it moved out of it all
come back, so the recovered file has a working import table, relocations and exports
and not just working code; an overlay (a signature, a MinGW COFF symbol table) is
appended at its original offset. The result is the file `upx -d` writes, except that
the import-address-table directory, `SizeOfHeaders` and each import descriptor's
`OriginalFirstThunk` keep real values where `upx -d` zeroes or recomputes them.
Everything else — the remaining methods (CL1B, DEFLATE, ZSTD, BZIP2), the
`win64/arm64` and `wince/arm` PE targets, UPX's exact-layout PE mode (PackHeader
version 14) and PE PackHeaders older than version 12, the remaining non-ELF targets,
a packed ELF shared library, the pre-12 ELF loader block layout, the
`ctojr`/PowerPC/RISC-V/delta filters — exits `1` with the thing it cannot do
**named**, and writes no file:

```text
error: ./x: unsupported UPX image: compression method 15 (DEFLATE)
error: ./x: unsupported UPX image: unimplemented UPX filter 0x80 (ctojr32: …)
error: ./x: unsupported UPX image: target format 43 (win64/arm64) -- only win32/pe and win64/pe (amd64) are implemented
error: ./x: no UPX PackHeader found
```

**`--raw-lzma` — when discovery cannot work.** A repacker that strips the
`PackHeader`, or a private packer that only borrows UPX's codec, leaves an image whose
payload is perfectly decodable and whose metadata is gone. `no UPX PackHeader found` is
then a correct answer and a dead end, because the one thing that gets past it —
*where the stream is* — is knowledge the reader already has:

```bash
unlace unpack ./keygenme.exe -o payload.bin --raw-lzma 0x1403ea000:0x14053e47c --json
#   "unpacked_size": 5489913,  "end_marker": false
```

`--raw-lzma START:END` skips discovery and decodes that range as one raw LZMA1 stream.
`END` is exclusive and `START+LENGTH` is accepted; endpoints are virtual addresses read
in hex — what you copy out of `unlace disassemble` or `unlace xrefs` — clamped to the bytes
the file actually stores for the section. `--raw-offsets` reads them as file offsets
instead, which is also the only reading available for an image no object parser
recognises.

Nothing declares the uncompressed size in this situation, so the decode runs to the end
of the *input* rather than to a length: **the size is a result, not a parameter**.
`--raw-max-size N` caps it (default 512 MiB) so a range that is not really a stream
fails instead of running until memory does. By default the range's first two bytes are
read as UPX's parameter prefix (`pb` in the low three bits of the first; `lc` and `lp`
in the low and high nibbles of the second); `--lzma-props pb,lp,lc` — or those two bytes
as hex, `--lzma-props 0x1a03` — overrides that for a stream carrying no prefix, and then
the range is stream body from its first byte. `--json` emits
`{binary,output,packer,codec,range_kind,range_start,range_start_hex,range_end,
range_end_hex,file_offset,file_offset_hex,lc,lp,pb,packed_size,compressed_size,
compressed_read,unpacked_size,end_marker}`.

What comes out is a payload, not a rebuilt executable — imports, relocations and a PE
header are not reconstructed, and `end_marker: false` is the normal answer because UPX
writes none. It is bytes to carve further, not a program to hand back to `unlace
decompile`.

That asymmetry is deliberate. A wrong unpacked binary is far more expensive than no
output at all: an unreversed filter leaves every call target in the file pointing
somewhere wrong while every size still adds up, the ELF still parses, and a reader has
no way to tell. So a run either produces the original file or refuses. Success is not
assumed from "it decoded" either — the walk requires the block stream to end on the
`UPX!` marker adjacent to the PackHeader (on a PE, to account for every byte of the
packer's trailer), to total exactly the original file size, and to reproduce **both**
of the packer's own Adler-32 checksums (a flipped literal byte
decodes to a wrong image of exactly the right length; only the checksum catches it).

### A UEFI firmware image

A file that holds a UEFI firmware volume (`_FVH` at offset 0x28 of an
8-byte-aligned header anywhere in it: a whole SPI flash image, `OVMF.fd`, a
bare `.fv`) is unpacked into its executable modules. Every volume is walked
FV -> FFS file -> section, into nested volumes and decompressing EDK2's LZMA
(also its x86-BCJ variant), Brotli and CRC32 GUID-defined sections. Each PE32
or TE section is written as `<UI name>.efi` / `.te` (the file GUID when there is
no UI section) into `<binary>.modules/` or `-o DIR`; `--list` only lists them,
and `--json` reports volumes, modules (file, GUID, name, FFS type, size) and the
sections it could not decode. EFI 1.1 standard compression sections and
EDK2 Tiano GUID-defined sections are decoded (`firmware/tiano.rs`, a port of
EDK2's `Decompress.c`; a standard section that fails as EFI 1.1 is retried as
Tiano, which some vendors store there). Each module is then an ordinary EFI image for the other subcommands. A pad file (the free
space EDK2 leaves in front of an aligned file) does not end a volume.

Beside the modules `unlace unpack` writes `unlace-uefi.index`, which the `uefi`
pass reads when a module of that directory is loaded: each module's FFS file
type (a PEIM and a standalone-MM module are entered differently from a DXE
driver) and, with `--protocols`, every protocol and PPI interface each module
installs. `--protocols` loads every module once (about 20 s for an OVMF image
on a development build); afterwards a `LocateProtocol` or `LocatePpi` in one
module carries a comment naming the module that installs the interface:

```sh
$ unlace unpack OVMF.fd --list | tail -2
SECURITY_CORE          DF1CCEF6-F301-4A63-9661-FC6030DCC880    45824  SecMain.efi
122 modules in 5 volumes
$ unlace unpack OVMF.fd -o fv --protocols >/dev/null
$ unlace decompile fv/StatusCodeHandlerPei.efi _ModuleEntryPoint | grep -B1 LocatePpi
                    /* gEfiPeiRscHandlerPpiGuid is installed by ReportStatusCodeRouterPei.efi (EFI_PEI_RSC_HANDLER_PPI at 0x829a90: Register=0x8297ff, Unregister=0x8298c8) */
  (*(*v2)->LocatePpi)(v2,&gEfiPeiRscHandlerPpiGuid,0,NULL,&v6);
```

### A dyld shared cache

```bash
unlace unpack dyld_shared_cache_arm64e --list [--json]        # index, address, install name
unlace unpack dyld_shared_cache_arm64e --image CoreFoundation # writes <cache>.CoreFoundation.unpacked
```

A dyld shared cache is not packed, but it is the same kind of first step: every
system library of an iOS or macOS release exists only inside one. Pass the main
cache file; its sub-caches (`.01`, `.27.dylddata`, `.44.dyldlinkedit`, ...) and
`.symbols` file are found beside it by the names its header records. `--list`
prints the images. `--image NAME` writes the chosen image as a standalone thin
Mach-O, the same rebuild every other surface does for itself (see
[`--image NAME`](#--image-name--one-image-of-a-dyld-shared-cache)). `--json`
reports `{binary, output, packer: "dyld_shared_cache", image, unpacked_size}` or,
with `--list`, `{binary, arch, mappings, images: [{index, address,
address_hex, path}]}`.

## `unlace decompile-graph` — the whole program as one JSON graph

```bash
unlace decompile-graph ./a.out                           # to stdout
unlace decompile-graph ./a.out -o graph.json --label v3  # to a file
unlace decompile-graph ./a.out --functions main,parse    # every node, two bodies
unlace decompile-graph ./a.out --jobs 12                 # the same document, 12 processes
```

One document holding every discovered function — its recovered signature,
parameters, C body and assembly — plus the call edges between them
(`crates/unlace-cli/src/decompile_graph.rs`). The same in-process
load-once path and the same flags as `decomp_all`
(`--functions`/`--addr`/`--max-fn-seconds`/`--max-fn-memory`/`--mode`/`--define-function`/
`--option`/`--slice`/`--target`/`--sleighpath`/`--jobs`; no `--json`, the document
always is), plus `-o/--output FILE` and `--label TEXT`, which is copied verbatim into
`binary.label` for a consumer that wants to stamp the document with its own
version. Written to stdout when `-o` is absent; with `-o` the file is the only
output.

**The document is C.** `codeC` names its language, so this surface refuses any
other — `--language rust` (or `--option setlanguage rust-language`) is an error
rather than Rust in a field called `codeC`, and the auto policy that follows a
rustc-built binary is off here. Use `unlace decompile` or `decomp_all --json` for the other
output languages.

**`address` is the key, not `name`.** A name repeats inside one document
whenever several addresses stand for one callable: a PLT thunk and the import
slot it forwards through are both `printf`, and a Mach-O image carries the two
plus its stub. A consumer keying rows or edges by name will collide.

**Every discovered function is a node.** A decoded forwarding relation also
supplies its pointer-slot node when the loader inventory omitted it, as ELF does
for a GOT slot behind a named PLT veneer. `--functions`/`--addr` narrow which
nodes get a decompiled *body*, not which appear — so `--functions main` buys the
whole call graph plus one body, at the price of one decompile. The bodies an
unfiltered run renders are exactly the ones `decomp_all` renders (the
CODE-backed target policy above); an address outside that policy is a labelled
row with no body even when `--addr` names it explicitly, and the run says so on
stderr.

**Both ends of every edge are rows of the same document.** Edges are the
`unlace xrefs` reference edges, walked through the same call-graph model
`--reachable-from` uses, and they carry that command's `kind` vocabulary: a
reference into the middle of a body resolves to the body, and one landing in no
discovered function (a `CALL 0x0` off a nulled relocation, a branch into a gap,
a materialized address that is a string) is not a call-graph edge and is not
emitted. Two runs of one command are byte-identical.

### The JSON document

```
{schemaVersion: 4,
 binary: {name,label,sourcePath,analysisImageBase,functionCount,edgeCount},
 functions: [{address,name,size,kind,parameters:[{ordinal,name,type}],signature,
              assembly,codeC,error,hasIndirectCalls,forwardsTo,isEntryPoint}],
 edges: [{callerAddress,calleeAddress,kind,calleeOrder}]}
```

| Field | Meaning |
|---|---|
| `schemaVersion` | `4`. Bumped whenever a field is added, removed or changes meaning. |
| `binary.label` | The `--label` string, `""` when not given. Never interpreted. |
| `binary.analysisImageBase` | The PE optional-header ImageBase, else the lowest non-empty loadable segment VMA — the same static VMA space as every address below. `null` for a relocatable object, which has no static base. |
| `address` / `size` | The node address and its byte extent. Loader-inventory nodes carry the same two numbers `unlace functions` reports; a forwarding pointer slot recovered only by the graph has size `0`. `address` is the document's only unique key — see above. |
| `kind` | `normal` a body of its own; `thunk` a body that only forwards (a PLT/stub-section entry, an imported name, or a lone jump); `import` a pointer slot the program calls through (a PE `.idata` entry, an ELF GOT slot recovered from its PLT veneer, or a Mach-O `__got`/stub slot); `data` any other named address that is not code (a Mach header symbol, an Objective-C class object); `external` a loader-defined undefined symbol with no bytes here at all. The last three are the rows with no body: this surface never decompiles an address that is not executable content, not even one `--addr` names. |
| `parameters` | The recovered parameters in ABI order. Empty for a row with no body. |
| `signature` | The `.h`-style prototype line, without the trailing `;`. `null` for a row with no body. |
| `assembly` | The function's instruction listing, one `<vma>  <MNEMONIC operands>` per line — the `unlace disassemble` walk, so an undecodable byte inside the body is a `.byte 0x..` row rather than the end of the listing. Present whenever a body was attempted, including when the decompile failed: the listing is what is left to look at. |
| `codeC` | The decompiled body, byte-identical to this function's `decomp_all --json` `code` — including the `--option structdefs on` type-definition preamble, which this document has nowhere else to carry (it has no header artifact). |
| `error` | Why this function has no `codeC`, when the decompile was attempted and failed. `null` with a `null` `codeC` means no body was attempted: a bodyless `kind`, or a `--functions`/`--addr` narrowing that did not select it. |
| `hasIndirectCalls` | The body contains a computed call (`CALLIND`). It files no edge when its destination is computed at run time; a `call qword ptr [slot]` through a fixed slot does file one, and sets this flag too, as does a call through a register loaded from that slot (`ldr x16,[x16,…]; blr x16`, `mov rax,[rip+slot]; call rax`). An indirect *branch* is not one — see `forwardsTo`. The call site is attributed to the row that contains it, the same rule that decides which function `unlace xrefs --from` lists an instruction under. |
| `forwardsTo` | Where a forwarding entry sends control: the destination of a direct lone jump, or the fixed pointer slot an indirect one reads. A non-null target is also a row and a `jump` edge endpoint. The slot half needs the jump to name it as a decode-time constant, which an x86 `jmp [rip+disp]` stub does (an x86-64 Mach-O `__stubs` entry forwards to its `__la_symbol_ptr` or `__got` slot) and an AArch64 `adrp`/`ldr`/`br x16` stub does not — an arm64 Mach-O `__stubs` entry is therefore `kind` `thunk` with a `null` `forwardsTo`, and the import slot it reaches is a row of its own found by name. `null` for anything that does not forward. |
| `isEntryPoint` | This row is the image's declared entry point, resolved through the inventory so an ARM `e_entry` carrying the Thumb mode bit still lands on it, and rebased so a Mach-O `LC_MAIN` — which states a `__TEXT`-relative file offset rather than a VMA — marks the row it names. A format that declares no entry point marks no row. |
| `edges[].kind` | The `unlace xrefs` kind, so the two surfaces cannot disagree: `call` a call, direct or through the fixed slot an imported API is called through; `jump` a tail call or a branch into a neighbouring entry; `data` an address handed to something else to call — the edge that gives `main` a caller, since `_start` passes it to `__libc_start_main` as a pointer rather than calling it; `vcall` an arm64e virtual call whose vtable slot holds the callee among several methods. A caller that both calls and mentions one callee gets one edge carrying the strongest of the two. |
| `edges[].calleeOrder` | Contiguous and zero-based per caller, in first-reference order, deduplicated on the callee. |

Rows are entry-VMA ordered, and each caller's edges follow that caller's order.
A field the program cannot supply is `null`, never a placeholder; a field that
could never be supplied is not carried at all, which is why there is no
module-qualified callee — the loader retains no library-module mapping.

```json
{
  "address": 4195940,
  "name": "authenticate",
  "size": 137,
  "kind": "normal",
  "parameters": [
    { "ordinal": 0, "name": "param_1", "type": "char *" },
    { "ordinal": 1, "name": "param_2", "type": "char *" }
  ],
  "signature": "unsigned long authenticate(char *a0,char *a1)",
  "assembly": "00400664  PUSH RBP\n00400665  MOV RBP,RSP\n...",
  "codeC": "unsigned long authenticate(char *a0,char *a1)\n{\n...",
  "error": null,
  "hasIndirectCalls": false,
  "forwardsTo": null,
  "isEntryPoint": false
}
```

Design notes and the reasoning behind each rule: spec §9.7.

## `unlace docs` — the manual, inside the binary

```bash
unlace docs                 # the topics, one per line, with a one-line summary
unlace docs cli             # print one of them
unlace docs --json          # [{topic, title, summary, bytes}]
unlace docs --all           # everything, concatenated, for piping into a context window
```

Every document is embedded at compile time with `include_str!`, so a release binary carries
its own manual and needs no checkout, no network and no `--sleighpath`. That is the point:
an agent handed only the binary can still discover the option catalog and the JSON schemas
it needs to drive it.

| Topic | Source | Why an agent wants it |
|---|---|---|
| `cli` | `docs/cli.md` | every subcommand, flag, exit code and JSON schema |
| `options` | `docs/options.md` | the generated option catalog with the symptom index — bad output → the flip that fixes it |
| `agents` | `CLAUDE.md` | the repo rulebook and the doc map |
| `phases` | `docs/phases.md` | the P0–P9 model, for reasoning about *which* decision to flip |
| `modes` | `docs/modes.md` | the `--mode` presets and the size thresholds `auto` selects on |

`docs/options.md` is generated (`unlace catalog --markdown > docs/options.md`) and dominates
the embedded bytes at ~281 KB. A test asserts the embedded copy is byte-identical to the file
on disk, so a rebuild cannot ship a stale catalog — the same hazard
`unlace-decomp/tests/options_md_fresh.rs` guards for the file itself.

Exit codes: `0` ok, `2` unknown topic (the message lists the valid ones).

## `unlace install-skill` — the agent skill, inside the binary

```bash
unlace install-skill                  # every agent whose config dir exists (~/.claude, ~/.codex, ~/.config/opencode)
unlace install-skill --agent opencode # just one: claude | codex | opencode | all
unlace install-skill --project        # ./.claude/skills, ./.agents/skills, ./.opencode/skills, to commit with a repo
unlace install-skill --dir DIR        # DIR/unlace-decompiler/SKILL.md, for any other agent
unlace install-skill --print          # write the skill to stdout, install nothing
```

`skills/unlace/SKILL.md` is embedded with `include_str!`, like the manual above, so the skill
always matches the binary that installs it and needs no checkout or network. It lands in
`<skills>/<name>/SKILL.md`, where `<name>` is the skill's frontmatter `name`. The user-level
roots honor `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, and `OPENCODE_CONFIG_DIR`. OpenCode scans
`$XDG_CONFIG_HOME/opencode/skills` (`~/.config/opencode/skills` when `XDG_CONFIG_HOME` is
unset or empty) and, when it is set, `$OPENCODE_CONFIG_DIR/skills` as well; the two are
additive, so installing into the override alone is enough
([skill discovery](https://opencode.ai/docs/skills/)). `--agent all` selects all three
agents. Each target is reported as `installed`,
`updated` or `current`; an existing copy that differs (another unlace version, or local edits)
is kept unless `--force` is given. A note on stderr says so when `unlace` is not on `PATH`,
since the skill invokes it by that name.

Exit codes: `0` installed or already current, `1` a write failed or a differing copy was
kept, `2` usage error or no agent config directory found.

## `unlace catalog` — option discovery (the LLM control API)

```bash
unlace catalog --json              # the flippable assertion list, for an agent
unlace catalog --markdown          # regenerate docs/options.md
unlace catalog --check             # fail on catalog/registration drift (CI)
unlace catalog --tier transform    # filter to the transform-tier control surface
```

By default, reads the static catalog directly from the linked engine library, without
starting `decomp_dbg` or loading SLEIGH specs. The single source of truth is
`settableTable`, generated from `crates/unlace-decomp/phases.toml`; the console's
`phase catalog` command uses the same emitter. `--json` emits a JSON **array** with one
object per option —
`[{option,values,default,destructive_as_default,phase,subphase,strength,rewind,issue,summary,
use_when,example,source_decompiler,inspiration,change_kind,tier,symptoms}]` — and `--option
NAME` keeps that shape with one element, so a consumer reads both the same way. `--tier`
filters the array exactly as it filters the table. It and
`unlace docs --json` (`[{topic,title,summary,bytes}]`) are the two array-rooted documents;
every other subcommand's `--json` is an object (`{binary,...}`, `{modes:[...]}`), and each
`--help` names its root. `--markdown` output is tier-grouped and symptom-indexed; `--check`
cross-checks the selected catalog against this `unlace` build's
`unlace_decomp::options::UNLACE_OPTION_NAMES` in-process.

`--decomp-dbg PATH`, or a non-empty `UNLACE_DECOMP_DBG` when that flag is absent, opts
text, JSON and check modes into the existing external console query. The flag takes
precedence over the environment; a missing explicitly selected binary is an error,
not a fallback to the local catalog. Build-identity warnings stay on stderr.
`--sleighpath` and `--engine` remain accepted for compatibility; neither selects an
external query on its own, and only that route uses their engine/specs configuration.
`--markdown` always describes this `unlace` build, even with an external override.

The rendered catalog is `docs/options.md`; the model behind it is `docs/phases.md` /
`docs/spec/`; the defaults are recorded in `docs/history.md`.

## `unlace specs` — the SLEIGH compiler

```bash
unlace specs -a specs/             # compile every .slaspec under a dir (slacomp's -a mode)
unlace specs <file.slaspec>        # compile one
```

A thin alias for `slacomp` (same CLI as upstream's `sleigh_opt`).

## `--slice ARCH` — which arch of a universal Mach-O

A Mach-O universal ("fat") binary is several thin images in one file, and every
unlace surface works on exactly one of them. With no override the pick is
deterministic: x86-64, else arm64, else the first arch present. `--slice ARCH`
names another (`x86_64`, `arm64`, `arm64e`, `i386`, `arm`, `ppc`, `ppc64`, …); a
`--target` SLEIGH id steers it too, by its leading arch stem. A slice the file
does not carry falls back to the default rather than failing.

```
$ unlace functions ./CrackMe --json | head -3          # the default slice
$ unlace strings ./CrackMe --json --slice i386         # the other one
```

It applies to every surface that reads the image — `decompile`, `functions`,
`decomp_all`, `strings`, `xrefs`, `disassemble`, `decompile-graph` — so an inventory, its `--summary`, and a string scan of the
same file all describe the same slice.

## `--image NAME` — one image of a dyld shared cache

A dyld shared cache (`dyld_shared_cache_arm64e` and the sub-caches beside it)
holds thousands of images, and every unlace surface works on the ones you name. Pass the
main cache file as the binary and name the image with `--image`: a full install
name (`/usr/lib/libobjc.A.dylib`), else a unique basename (`libobjc.A.dylib`,
`CoreFoundation`), else a unique basename without its last extension (`libobjc.A`).
Without `--image`, a cache of one image loads it, and a larger one exits `2` with
the image count; an unknown or ambiguous name exits `2` with the closest matches.
`unlace unpack <cache> --list` lists the images. `--image A+B+...` adds companion
images to the same program: their code, data and symbols are mapped beside `A`'s,
so a function in `B` that `A` calls can be decompiled in the same run.

```
$ unlace decompile dyld_shared_cache_arm64e --image libobjc.A.dylib class_copyMethodList
$ unlace functions dyld_shared_cache_arm64e --image CoreFoundation --json
```

The image is rebuilt as a thin Mach-O before anything parses it, and every
segment keeps its address in the cache, so addresses match `ipsw` and crash logs.
Pointers in its data are rewritten from the cache's slide-info chains (v2, v3
with arm64e auth pointers, v4 of a 32-bit `arm64_32` cache, v5) to their targets. Its local symbols come from the
`.symbols` file, in place of the `<redacted>` placeholders in its own symbol
table. Calls into other images name their targets: a `bl` to a `__TEXT_STUBS`
stub island, or to another image's stub, renders as the callee
(`os_unfair_lock_lock_with_options(...)`), and so does a load through a `__got`
slot the cache builder coalesced. `--option dyldcrossrefs off` shows the raw
island addresses instead. `--image` is global: it applies to every subcommand
and is passed to the `decomp_dbg` subprocess through `UNLACE_DYLD_IMAGE`. The
console spells it `option dyldimage NAME`, given before `load file`; it is
accepted before any image is loaded.

### Several images, and `--follow-images N`

A call followed out of one image ends in another. Join image names with `+` to
load them as one program:

```
$ unlace decompile dyld_shared_cache_arm64e --image Foundation+CoreFoundation __NSLogv
$ unlace decompile dyld_shared_cache_arm64e --image Foundation+CoreFoundation 0x1870ac53c --addr
```

A `+` that is part of an image's own name does not split it: `--image
libc++.1.dylib` is one image and `--image libc++.1.dylib+libc++abi` two. The
longest run of `+`-joined pieces that names an image wins, and `libc++` alone
names no image (it is not read as `libc`).

Each image is rebuilt on its own and the results are joined into one thin
Mach-O: every segment at its cache address, one symbol table, one
indirect-symbol table, one function-starts table. `functions` lists the
functions of every image, and `unlace unpack --image A+B` writes the joined file.
The joined images may hold at most 255 sections together (a Mach-O symbol names
its section in one byte); four or five large frameworks fit.

`decompile`, `disassemble` and `xrefs` also load an image on demand. Each `0x`
address of the request that lies outside the loaded images is looked up in the
cache's image ranges, and the image that holds it is added, with a note on
stderr:

```
$ unlace decompile dyld_shared_cache_arm64e --image Foundation 0x186db0400 --addr
[unlace] 0x186db0400 is a stub for 0x1870ac53c, which lies in /System/Library/Frameworks/CoreFoundation.framework/CoreFoundation; loading that image too
void __CFLogvEx3(...)
```

A stub-island address belongs to no image, so `decompile` and `disassemble`
follow the stub to the function it jumps to and answer for that function.
`xrefs` does not: the island is the address the call sites reference.
`--follow-images N` (global, default 2) bounds how many images one request may
add; `--follow-images 0` turns the lookup off, and the request then fails with
"not mapped in this input" and a note naming the image to add. A call through
a stub island still renders as a named import of the calling image, so `xrefs
--to` the callee's own address lists the direct calls only.

An app bundle is the same question on disk: an `.app`'s executable calls its
frameworks through `__stubs`, and the frameworks ship in its `Frameworks/`.
`decompile`, `disassemble` and `map` of such a stub address go to the function
in the framework beside the binary that exports the stub's symbol (`@rpath`
expanded through the binary's `LC_RPATH`s and the bundle's `Frameworks/`), with
a note on stderr; `--follow-images 0` keeps the stub.

```bash
unlace decompile Demo.app/Demo 0x10619c4b0
# [unlace] 0x10619c4b0 is a stub for _$s3Net6ClientC4sendyyF from
#   @rpath/Net.framework/Net; following it into Demo.app/Frameworks/Net.framework/Net
#   at 0xa2b4 (--follow-images 0 keeps the stub)
```

## `--option kernelcache ID` — one entry of an Apple kernel collection

An iOS or macOS kernelcache is an `MH_FILESET`: the kernel and every kext, each
with its own Mach-O header, in one file (raw, or inside an IMG4 / IM4P
container). unlace loads one entry: the kernel by default, or the entry
`--option kernelcache <bundle-id>` names, by full id or a unique dotted suffix
(`--option kernelcache list` prints them all). Like `--image`, the choice
applies to the whole invocation: `functions`, `decompile`, `disassemble`,
`xrefs`, `strings`, `crypto`, `blobs`, `decomp_all`, `decompile-graph` all read the same entry. So does `--option dyldimage NAME`,
the option spelling of `--image`. Given more than once, the last one wins. The
option overrides `UNLACE_KERNELCACHE` (or `UNLACE_DYLD_IMAGE`) set in the
environment, and `--option dyldimage` overrides `--image`.

```
$ unlace xrefs fileset_calls.macho --to pmgr_wait_pending --option kernelcache com.example.driver.PMGR
# 5 references to pmgr_wait_pending @ 0xfffffe0007007840
0xfffffe0007007808	call	pmgr_set_perf_state+0x8	bl 0xfffffe0007007840
...
0xfffffe0007007868	call	pmgr_idle_enter+0x8	bl 0xfffffe0007007840
```

The reference walk decodes only the loaded entry. An address another entry
holds is not decoded, and `xrefs` says which entry it is in. For `--to`, the
rows are the loaded entry's own references to it. `coverage.notes` carries the
explanation, also printed as a `note:` line:

```
note: 0xfffffe0007007000 is in the MH_FILESET entry com.apple.kernel, not in com.example.driver.PMGR, the entry loaded: only references made from com.example.driver.PMGR are listed; `--option kernelcache com.apple.kernel` loads that entry
```

### `--option kernelcache-boot PATH` — the collections a System or Auxiliary collection links

A macOS `AuxiliaryKernelExtensions.kc` (third-party kexts) or
`SystemKernelExtensions.kc` points into the boot collection with fixups that
are offsets from the boot collection's base, so it cannot be resolved from its
own bytes. unlace looks in the directory of the input for the collection whose
UUID the input's `__PRELINK_INFO` names (`_BootKCID`, and `_PageableKCID` for
the System collection), rebases those pointers against it and names the kernel
functions they reach:

```
$ ls
AuxiliaryKernelExtensions.kc  BootKernelExtensions.kc
$ unlace decompile AuxiliaryKernelExtensions.kc gadget_start
[unlace] MH_FILESET: loaded com.example.driver.Gadget (entry 1 of 1, 1 chained-fixup pointers rebased, 2 pointers into the boot collection rebased from BootKernelExtensions.kc (2 functions named)); ...
void gadget_start(unsigned long a0)
{
  kernel_add(a0,7);
}
```

On a Mac the two files are `/Library/KernelCollections/AuxiliaryKernelExtensions.kc`
and `/System/Library/KernelCollections/BootKernelExtensions.kc`.

Only an input with pointers into another collection reads any other file.
`auto` then opens the regular files of the input's directory (at most 4096
entries) for their first 16 bytes, and reads whole only the `MH_FILESET` ones
(at most 16, never the input itself) until the UUID matches; the load note
names the file it used. `--option kernelcache-boot PATH` names the file (raw,
or an IMG4 / IM4P container) or a directory to search instead; `off` reads no
other file. A file with a different UUID is not used. When no file matches,
the pointers stay unresolved and the note says how many and which UUID is
missing. Like
`kernelcache`, the option applies to the whole invocation and overrides
`UNLACE_KERNELCACHE_BOOT`.

## `--member NAME` — one member of an archive

A static library (`libfoo.a`) is an `ar` archive of relocatable objects, and
every unlace surface works on one of them. Pass the archive as the binary and name
the member with `--member NAME`, or spell both as one path, `libfoo.a:NAME`.
`--member` with no name after it (last, or before another flag) lists the
members with their sizes; with `--json` the listing is
`{archive, members: [{name, size, object}]}`, where `object` says whether the
member is an object file unlace can load. A name the archive stores more than
once (common in static libraries built from several directories) is listed and
selected as `NAME#K`, its K-th occurrence: `--member cpu.o#2`. An argument
that is an existing file is never split at a `:`.

```
$ unlace functions libm2.a --member
a1.o	1064
a2.o	1064
$ unlace decompile libm2.a --member a2.o cube
$ unlace decompile libm2.a:a2.o cube
```

Without a member, an archive of one object loads it. Otherwise the member is
the one that defines a symbol the arguments spell, and a `note:` line on stderr
names it:

```
$ unlace decompile libm2.a cube
note: libm2.a: using member a2.o
int cube(int a0)
{
  return a0 * a0 * a0;
}
```

When no member, or more than one, defines such a symbol, the run exits `2` and
lists the object members to choose from. An unknown member name, and `--member`
on an input that is not an archive, also exit `2`.

`unlace functions <lib.a>` with no member lists every object member, each name
prefixed with its member (also when the archive holds only one):

```
$ unlace functions libm2.a
0x400000	a1.o:sq
0x400000	a2.o:cube
```

With `--json` that is `{archive, members: [{member, functions}]}`, where
`functions` is the member's own `unlace functions --json` document. A member
that does not load is skipped with a `note:` line. `--summary` describes one
image, so it needs a member.

The selected member is loaded exactly as the same `.o` file is: its relocations
are applied, and a call into another member stays an external reference,
because members are not linked against each other. The member is written to a
temporary file for the run (`<tmp>/unlace_ar_*/<archive>/<member>`), removed on
exit, and a `binary` field in JSON output names that file. A thin archive
stores only member paths, so its members load from their own files: each path
is resolved against the archive's directory as `ar` does, only a regular file
is read, and a member whose path leaves that directory is named in a `note:`
line when it loads. `--raw-image` reads the file as bytes and skips all of
this. `--member`
applies to `decompile`, `decomp_all`,
`decompile-graph`, `map`, `functions`, `disassemble`, `raw-pcode`, `read`, `xrefs`,
`strings`, `crypto` and `blobs`; `unlace fid build` reads a whole archive itself.

### tar, zip and U-Boot FIT inputs

A tar archive (plain or gzip-compressed), a zip archive and a U-Boot FIT image
take the same spellings. A member is named by the path the archive stores, or
by the name of its `/images` node in a FIT:

```
$ unlace functions objs.tar --member
sq.o	1064
notes.txt	14
lib/cube.o	1064
$ unlace decompile objs.zip --member lib/cube.o cube
$ unlace decompile objs.tar.gz:sq.o sq
$ unlace decompile objs.zip cube            # the member defining cube
```

Zip members are read from the central directory, stored or deflated (other
methods and encrypted members are listed, and refused when selected); an
inflated member is checked against its size and CRC-32. Tar members are the
regular files, under their `ustar` prefix, GNU long name or pax `path`.

A FIT listing adds what each image node states, and `--json` carries the same
as `type`, `arch`, `os`, `compression`, `load` and `entry`:

```
$ unlace functions fit.itb --member
kernel-1	100	type=kernel	arch=arm64	os=linux	compression=gzip	load=0x80080000	entry=0x8008000c
fdt-1	137	type=flat_dt	arch=arm64	compression=none
$ unlace decomp_all fit.itb
note: fit.itb: using member kernel-1 of the default configuration
[unlace firmware] U-Boot FIT image: 100 bytes at 0x80080000, target AARCH64:LE:64:v8A, entries [8008000c]
```

With no member named, a FIT loads the `kernel` (else the `firmware`) of its
default configuration, else its only image with a load address. An image with
a `load` property that is not itself an object file is loaded as a raw image
at that address, with the processor its `arch` names and its `entry` as the
entry point, exactly as a U-Boot legacy image is (`decompile`,
`decomp_all` and `functions`, with the FIT as the
first argument); `gzip` data is inflated, and an image under another
compression is listed and refused when selected. Image data may be inline or
external (`data-offset`, `data-position`).

A tar or zip archive that holds no object file is left to the loader unless a
member is named, so it fails as it did before. A gzip stream that is not a
tar, and a device tree with no `/images` node, are not archives. An inflated member is
limited to 1 GiB; a stored one is read in place, as large as the input. A
`.tar.gz` is inflated whole before a member is chosen, so the 1 GiB limit is on
the whole decompressed tar: two 600 MiB members fail together.

## `--rules FILE` — p-code rewrite rules from a file

```bash
unlace decompile ./a.out right_context --rules rules.toml
unlace decomp_all ./a.out --rules rules.toml --rules more.toml --json
```

A rule file adds p-code rewrite rules to the simplification pools for one run, without writing
Rust. `unlace decompile` and `unlace decomp_all` take it, with and without `--json`, and each
`--jobs` worker loads it too. The flag repeats: files, and the rules in each, are registered in the
order given, before any `--option` is applied. A run without `--rules` is unchanged, and so is a
run whose rules match nothing.

```toml
# The processor masks the count of a 64-bit shift to six bits, and the lifted code says so.
[[rule]]
name = "shiftmask64"
group = "analysis"
match = "INT_RIGHT(x:8, INT_AND(n:1, 0x3f))"
replace = "INT_RIGHT(x, n)"
```

```
$ unlace decompile ./a.out right_context
  return p->i32[7L >> ((unsigned char)shift & 0x3f)];
$ unlace decompile ./a.out right_context --rules rules.toml
  return p->i32[7L >> (signed char)shift];
```

unlace checks that a rule is well formed. It does not check that the rule keeps the meaning of the
code: the rule above drops a mask that changes the result for a count of 64 or more.

### The file

A file is TOML with one `[[rule]]` table per rule, and optionally `[[pattern]]` tables
(*Patterns over several ops* below). Each `[[rule]]` table has exactly these four keys, all
strings:

| Key | Meaning |
|---|---|
| `name` | The rule's name in its pool: lower-case letters, digits and `_`. No other rule of the run has it, built-in rules included. A spent time budget names the rule by it. |
| `group` | Where the rule runs: it is added behind the last built-in rule of this group, in the pool that holds the group (table below). |
| `match` | The pattern: an op, the one the rule fires on. |
| `replace` | What the op becomes: an op tree over the captures and constants, one capture, or one constant. |

`match` and `replace` are expressions:

| Form | Meaning |
|---|---|
| `OPCODE(a, b)` | An op and its inputs. Opcodes are spelled as `unlace raw-pcode` prints them. |
| `x` | A capture: a lower-case name. In a pattern it matches any Varnode, a constant included. A name used twice is one Varnode, or two constants of one size and value. |
| `0xff`, `255`, `-1` | A constant with this value at the size of its place, which is at most 8 bytes; a negative value is two's complement. |
| `0x80/0xf0` | Pattern only: any constant `c` with `c & 0xf0 == 0x80`. `0/0` is any constant. |
| `expr:N` | The same, `N` bytes wide: `x:1`, `0xff:4`, `INT_ZEXT(x):8` (an op's size is its output's). |

An expression holds at most 256 ops, captures and constants.
In a pattern an input written as an op must be written by an op of that opcode, in any block.
The two inputs of a commutative op (`INT_ADD`, `INT_MULT`, `INT_AND`, `INT_OR`, `INT_XOR`,
`INT_EQUAL`, `INT_NOTEQUAL`, `INT_CARRY`, `INT_SCARRY`, `BOOL_AND`, `BOOL_OR`, `BOOL_XOR`,
`FLOAT_ADD`, `FLOAT_MULT`, `FLOAT_EQUAL`, `FLOAT_NOTEQUAL`) match in either order.

A rule may use these opcodes. Their sizes must fit, in the file and in the function:

| Opcodes | Sizes |
|---|---|
| `INT_ADD` `INT_SUB` `INT_MULT` `INT_DIV` `INT_SDIV` `INT_REM` `INT_SREM` `INT_AND` `INT_OR` `INT_XOR` `FLOAT_ADD` `FLOAT_SUB` `FLOAT_MULT` `FLOAT_DIV` | Two inputs; both are as wide as the output. |
| `INT_NEGATE` `INT_2COMP` `FLOAT_NEG` `FLOAT_ABS` `FLOAT_SQRT` `CEIL` `FLOOR` `ROUND` | One input, as wide as the output. |
| `INT_LEFT` `INT_RIGHT` `INT_SRIGHT` | The first input is as wide as the output; the shift amount has any size. |
| `INT_EQUAL` `INT_NOTEQUAL` `INT_LESS` `INT_LESSEQUAL` `INT_SLESS` `INT_SLESSEQUAL` `INT_CARRY` `INT_SCARRY` `INT_SBORROW` `FLOAT_EQUAL` `FLOAT_NOTEQUAL` `FLOAT_LESS` `FLOAT_LESSEQUAL` | Two inputs of one size; the output is 1 byte. |
| `BOOL_NEGATE` `BOOL_AND` `BOOL_OR` `BOOL_XOR` | Every input and the output is 1 byte. |
| `INT_ZEXT` `INT_SEXT` | One input, narrower than the output. |
| `SUBPIECE` | The output is a narrower part of the first input. The second input is a constant: the number of low bytes left out. |
| `PIECE` | The output is the first input (the high part) joined to the second (the low part). |
| `FLOAT_NAN` | One input; the output is 1 byte. |
| `POPCOUNT` `LZCOUNT` `INT2FLOAT` `FLOAT2FLOAT` `TRUNC` | One input; the two sizes are not related. |

Every other opcode is refused: `COPY`, the ones that read or write memory (`LOAD`, `STORE`),
change control flow or call, and the ops only the decompiler writes (the joins of control-flow
paths, pointer arithmetic, casts).

**Sizes.** A size the file does not give follows from the opcodes and from the captures, and the
replacement is as wide as the matched op's output. A size that is still open is read from the
function: `INT_AND(x, 0xff)` matches at every size `0xff` fits, and a `1` in its replacement is
then as wide as `x`. The rule does not fire where the sizes it finds do not fit its replacement,
where a floating-point op would get a size the processor has no format for, or where a constant
would be wider than 8 bytes. A shift amount or a `SUBPIECE` offset that the replacement gives no
size is 4 bytes wide. Anything else in the replacement that gets a size from nowhere is an error:
write it, as in `INT_ZEXT(SUBPIECE(x, 0):1)`.

**What firing does.** The matched op keeps its place and its output and takes the opcode and the
inputs of the replacement's root; a replacement that is one capture or one constant makes it a
`COPY`. The ops inside the replacement are new ops in front of it, at its address. An op the
pattern matched below the root is removed when nothing reads it any more, and stays when
something does.

### Where a rule runs

| Pool | When it runs | Groups |
|---|---|---|
| `oppool1` | Inside the main loop, after each round of SSA construction and type inference, repeated until no rule fires. | `deadcode`, `analysis`, `nodejoin`, `canonicalcompare`, `subvar`, `conditionalexe`, `floatprecision`, `typerecovery`, `segment`, `protorecovery`, `doubleload`, `doubleprecis` |
| `oppool2` | Later in the same loop, after block structuring. | `stackvars` |
| `cleanup` | After the main loop has reached its fixed point, before variables are merged. | `cleanup`, `splitcopy`, `splitpointer`, `constsequence`, `bitfields` |

`analysis` is the group for an ordinary simplification: the built-in rules run on its result.
A rule in a `cleanup` pool group sees the final data flow, and nothing simplifies what it writes.
The group also decides which pipelines keep the rule: jump-table recovery runs a reduced pipeline
on a partial copy of the function with the groups `deadcode`, `analysis`, `canonicalcompare`,
`subvar`, `conditionalexe`, `segment` and `stackvars`, so a rule in one of them fires there too.

### A refused file

The file is read and checked before anything is loaded. Every refused rule is reported on stderr
as `FILE:LINE: rule "NAME": ...` with the line of the key at fault, and the run exits 2:

```
$ unlace decompile ./a.out main --rules bad.toml
error: bad.toml:4: rule "unknownop": match: unknown opcode INT_ANDD at character 1 of `INT_ANDD(x, 0xff)`
bad.toml:10: rule "sizes": match: size mismatch: both inputs of INT_AND are as wide as its output, but `x:1` is 1 byte and `y:2` is 2 bytes, in `INT_AND(x:1, y:2)`
bad.toml:17: rule "unbound": replace: unbound capture `y`: the pattern does not name it
bad.toml:23: rule "wider": replace: the replacement is not as wide as the matched op's output: the output of an extension is wider than its input, in `INT_ZEXT(x)`
bad.toml:27: rule "nogroup": unknown group `nosuch`: the groups are deadcode, analysis, ...
```

The checks: the TOML syntax and the keys; the name, which no built-in rule and no other rule of
the run's files has; the group; the expression syntax; that each
opcode exists, can be used and has its number of inputs; the sizes of each side; that every
capture of `replace` is named by `match`; that the replacement is as wide as the matched op's
output; and that the pattern does not match a part of its own replacement, which would make the
rule fire on what it wrote without end.

### Rules that do not settle

A pool repeats until no rule fires. Two rules that undo each other never get there, and a built-in
rule can be one of the two: `INT_AND(x:4, 0xff)` to `INT_ZEXT(SUBPIECE(x, 0):1)` is undone by the
built-in `subzext`. No check finds such a pair. The function ends in one of two ways:

- When the two rules keep changing the opcode of one op, at its time budget (`--max-fn-seconds`),
  as a failed function whose error names the pool and both rules. With the budget turned off
  (`--max-fn-seconds 0`) such a run does not end.

  ```
  error: decompilation failed for f in ./a.out: per-function decompile budget exceeded (120 s) in action oppool1 (rules subzext and lowbyte keep changing one op)
  ```

- Otherwise at the engine's limit of 100000 repeated passes, with the warning `Stopped repeating
  after 100000 passes that kept changing the function` on the function, whose code is what the
  last pass left.

### Patterns over several ops

A `[[rule]]` matches one expression tree, rooted at the op it rewrites. A `[[pattern]]` table
in the same file finds several ops joined by their data flow -- loads and stores included --
in one block or a short run of blocks, and replaces them with a call of a named helper or with
a new computation. A file may hold both kinds, in any order; a file of `[[rule]]` tables reads
as it always did.

```toml
# A list entry unlinked from its neighbours: Linux __list_del_entry, Windows RemoveEntryList.
[[pattern]]
name = "listremove"
group = "analysis"
ops = [
    "f = LOAD(OFFSET(e:8, 0))",
    "b = LOAD(OFFSET(e, 8))",
    "STORE(OFFSET(b, 0), f)",
    "STORE(OFFSET(f, 8), b)",
]
blocks = 3
replace = ["call unlink_entry(e)"]
```

```
$ unlace decompile ./a.out del_entry
  v1 = e->next;
  v2 = e->prev;
  ((list **)v1)[1] = v2;
  *(list **)v2 = v1;
$ unlace decompile ./a.out del_entry --rules list.toml
  unlink_entry(e);
```

| Key | Meaning |
|---|---|
| `name`, `group` | As for a `[[rule]]`. |
| `ops` | The ops to find, an array of strings, each `[x =] OPCODE(input, ...)`. `x =` names the op's output. A capture used in several ops is one Varnode: that is how the ops are joined. At most 16. |
| `where` | Optional checks on the captures (below). |
| `blocks` | Optional, 1 to 4, default 1: how many blocks the ops may span. |
| `replace` | What the ops become, an array of statements run in order (below). At most 16. |

An input of an op is an expression as in a `[[rule]]`, or `OFFSET(expr, N)`: a pointer that is
`expr` plus `N` bytes, through copies, casts, additions of a constant and constant pointer
steps. When `expr` is a capture already found, any pointer computed from the same base with
the right difference matches, so `OFFSET(e, 8)` finds `it + 16` once `e` is `it + 8`.
`LOAD(ptr)` and `STORE(ptr, value)` leave out the address space. An op may be any whose
effect is its output (the opcodes a `[[rule]]` may use), `COPY`, `CAST`, `PTRADD`, `PTRSUB`,
`LOAD` or `STORE`; control flow, calls and joins are refused.

The pattern is tried at every op of the opcode of its last op in `ops`. Each other op is the
op that writes its named output, when a capture already holds that output, and otherwise any
op of its opcode in the run of blocks around. The ops need not be in the order written.

| `where` check | Holds when |
|---|---|
| `const(x)`, `nonconst(x)` | `x` is a constant, or is not. |
| `distinct(x, y)` | `x` and `y` are different Varnodes and not equal constants. |
| `x == y + 8`, `n < 16`, ... | Both sides are constants: a constant capture plus or minus a number, or a number, compared as signed values with `==`, `!=`, `<`, `<=`, `>`, `>=`. |

| Statement | Effect |
|---|---|
| `call NAME(arg, ...)` | A call of the helper `NAME`, placed after the last op found. An argument is a capture, a constant (as wide as a pointer unless sized: `0:4`), or an op tree over them. |
| `x = call NAME(arg, ...)` | The op that wrote `x` becomes the call, its result `x`. |
| `x = expr` | The op that wrote `x` computes `expr` instead: an op tree, a capture or a constant, sized as for a `[[rule]]` replacement. |

`memcpy`, `memset` and `strlen` name the typed built-ins unlace prints as `builtin_memcpy`,
`builtin_memset` and `strlen`; any other name is a helper of that name that only the
pattern's calls use.

**Blocks.** With `blocks` above 1, the ops may lie in a run of blocks where each block's only
predecessor is the block before it, and every other successor of that block ends the function
without returning (a trap, `__fastfail`, a call that does not return). So the integrity checks
of a checked build may sit between the ops.

**What a match must allow.** unlace rewrites a match only when that keeps what the function
does, apart from what the replacement says:

- Between the first and the last op found, no other op stores, calls, or reads memory after
  the first store found.
- Every `STORE` found is removed. Any other op found is removed when only the removed ops read
  it, and kept otherwise; a kept `LOAD` must come before the first store found. A capture a
  statement reads keeps the op that wrote it.
- A capture an `x = ...` statement reads is written before the op that wrote `x`.
- The sizes of every statement fit, as for a `[[rule]]` replacement.

As for a `[[rule]]`, unlace does not check that the replacement means what the ops did. It
does not check that a pattern stops matching what it wrote either; see the next section.

The checks when the file is read: the keys and their types, `blocks`, each op's opcode and
number of inputs, that a `STORE` names no output and no output is named twice, that every
capture of `where` and `replace` is named in `ops`, that `x =` names the output of an op, that
no capture is set twice, the statement syntax, and that a helper is not named like an opcode.
A refused pattern is reported like a refused rule, with the line of the key at fault:
`bad.toml:5: rule "bad": replace: unbound capture `q` in `call f(q)`: no op names it`.

unlace ships one pattern file of its own, behind option `listidioms` (`docs/options.md`): the
inline list operations of Windows `LIST_ENTRY` and Linux `list_head`.

### From the library and the console

`Decompiler::with_rules_file(path)` (`unlace::unstable::hooks`, `docs/api.md`) adds a rule file to
a `Decompiler`; it returns the same messages as an `Error::Request`. In `decomp_dbg` the command is
`rewrite rules FILE`, given after the load and before any `option` line.

## `unlace fid` — function identification by fingerprint

`unlace fid build <lib.a|*.o ...> -o <out.fid> --lang <id> --cspec <id> [--assert <directive | @file>]..`
writes a unlace `.fid` database of FID fingerprints; `--option listing on --option fid on` with the
`unlace_fid_db` environment variable naming it renames matching stripped functions
(see `docs/options.md`, option `fid`). Use `--option fid strict` to require
the same record to match the specific hash and code-unit count as well. Strict
mode can reject correct matches, and both modes leave multi-name buckets
unresolved. The specific hash includes operand values that change between
links, so strict suits a database built from the same link as the target;
against a `libc.a` database it keeps only a few percent of the correct names.
A name strict declines still counts against a different FLIRT name at that
address.

### Which database applies, and what a run says about it

A `.fid` header records the language (`--lang`) and compiler spec (`--cspec`)
it was built for. A database applies to an image only when its header language
has the image language's processor, address size and instruction byte order as
the `.ldefs` define them, which is Ghidra FID's rule. The variant and the compiler
spec do not take part: an `x86:LE:64:compat32` or `--cspec windows` database
applies to an `x86:LE:64:default` gcc image, while an `AARCH64:LE:64:v8A` or
`x86:LE:32:default` one does not, and a header language no loaded `.ldefs`
defines applies to nothing. The `.ldefs` facts are not always the id's fields:
`MIPS:BE:64:64-32addr` has a 32-bit address size, and `ARM:LEBE:32:v8LEInstruction`
and `AARCH64:BE:64:v8A` have little-endian instructions.

`unlace fid build` refuses an object whose own language, the one unlace decodes it
with, `--lang` does not apply to: it exits 1 without writing the database, and an
archive member is skipped with the same reason. An archive whose object members
`--lang` describes none of is refused the same way, rather than written as an
empty database. `unlace fid query` exits 1 on a database that does not apply to its
binary.

When `unlace_fid_db` names a database and the FID pass runs, the run says what
became of it:

| `status` | Meaning |
|---|---|
| `loaded` | Read, applies to the image, matched against. |
| `missing` | No file at that path. |
| `unreadable` | The path exists but cannot be read (a directory, no permission). |
| `invalid` | Not a unlace `.fid` (bad magic, unsupported version, truncated). |
| `incompatible` | A valid database whose language does not apply to the image. |

Every status but `loaded` is printed once on stderr (by the text `decompile` too,
whose console session prints it at `read symbols`), and the run still exits 0:
the database only adds names, every function is still listed and decompiled under
its placeholder, and one database set for a batch of mixed-architecture images is
expected to be incompatible with some of them.

```
$ unlace_fid_db=$PWD/aarch64.fid unlace functions stripped --json > out.json
warning: FID database /work/aarch64.fid: database language AARCH64:LE:64:v8A (AARCH64 64-bit, little-endian instructions) does not apply to image language x86:LE:64:default (x86 64-bit, little-endian instructions): the processor differs; no function was matched against it
```

The `--json` documents of `functions`, `functions --summary`, `decompile` and
`decomp_all` carry a top-level `fid_databases` array with one
`{path, status, records, language, compiler_spec, reason}` per configured
database. `records`, `language` and `compiler_spec` come from the header and are
`null` when it was not read; `reason` is `null` for `loaded`. The `--summary`
document also lists the stderr sentence in `warnings`, and its text form prints
`fid database\t<status>\t<records>\t<path>`. The key is absent when no database
is configured or FID did not run, so those documents are unchanged. FID runs when
it is on (`--option fid on`, or the `aggressive` mode `auto` picks below 500 KiB)
and the Listing is built (`--option listing on`, also set by `aggressive` and by
`decompile` and `decomp_all`). A `sub_` name beside a `loaded` database means
its fingerprint had no unique match; beside any other status, nothing was looked up.

### Build a FID database

When an input symbol has a nonzero size, `unlace fid build` clips its linear
decode to that size and the next function entry. ARM32 Thumb function symbols
are decoded in Thumb mode at their even address. Symbols without a size retain
the next-entry approximation. Rebuilding an older database can change its
records because trailing padding is no longer included; existing databases
remain readable, but need rebuilding to benefit from the new extents.

A record also keeps its function's prototype, parameter names and the types
they need when the builder knows them. It reads them from the object's debug
information, and `--assert` states them for an object without any, in the
syntax of `unlace decompile --assert`: `prototype <name> <declaration>` for a
function and `typedef <declaration>` for each type the prototypes use, one
directive per line in `@file`. A stated prototype replaces a read one, and one
naming no record is reported. The summary line counts the described records.
A structure or union two objects define differently is kept only as a forward
declaration in every record, an enumeration they define differently is left
out, and its name is listed on stderr, whatever order the objects come in.

```
$ clang -O2 -g -c fidlib.c && unlace fid build fidlib.o -o fidlib.fid --lang x86:LE:64:default --cspec gcc
unlace fid build: wrote fidlib.fid (1 record(s), 1 with a prototype, 222 bytes)
$ unlace_fid_db=fidlib.fid unlace decomp_all stripped --option fid on
int parse_header(unsigned char *buf,unsigned int len,hdr *out)
```

On a match the prototype declares the function that has the record's name,
and its callers type their arguments from it. Debug information and every
other prototype source of the image come first, and an `--assert` of the run
replaces it. Two things drop it, each with a warning in the function's header
(and in the `warnings` of its JSON record): a declaration that does not parse
against the image's types, and a body that reads a parameter the prototype
does not declare. A database with prototypes is format version 2, which an
older unlace reports as `invalid`; one without is still written as version 1,
and version-1 files load unchanged.

### `unlace fid query` — candidates for an address, without renaming

`unlace fid query <binary> --db <file.fid> --addr <address> [--addr <address> ...] --json`
reports full-hash candidates without renaming. Addresses are hex, `0x` optional.
The unlace `.fid` database must apply to the binary (see above); Ghidra `.fidbf`
is not supported.

For one address, the JSON root contains `binary`, `database`, `requested_address`,
`address`, `entry_source`, `instruction_boundary`, `identity_verified`, `status`
and `candidates`. `requested_address` is the input; for an ARM32 Thumb pointer
`address` has its low bit cleared. `entry_source` is `discovered` when the initial
Listing already has a function there, or `user_supplied` when the query adds it.
`instruction_boundary` is `instruction_start`, `inside_instruction`, `undecoded`,
or `non_executable`, according to the initial Listing. These are analysis facts,
not proof that the address is a function entry.

Status `single_candidate` means the full-hash bucket has one distinct name;
`ambiguous` means multiple names and `no_match` an empty bucket. These three also
carry `database_format` (`unlace_fid`), `language`, `match_basis` (`full_hash`) and
the function's own `full_hash`, `specific_hash` and `code_unit_size`; each candidate
is `{name, specific_hash, specific_hash_matches, code_unit_size, code_unit_size_matches, prototype}`, sorted by name;
`prototype` is the record's C declaration, or `null` when it carries none.
`identity_verified` is always false: even a single candidate can be wrong, and
functions whose masked bodies are identical share a bucket, so one name can be
reported at several addresses. Specific hashes are reported for comparison and do
not decide the match. The result summarizes their agreement as
`specific_hash_evidence`: `matching_candidate`, `no_candidate_matches`, or
`no_candidates`. `unavailable` includes a `reason`, such as `too_short` (fewer
code units than FID hashes), `mask_failed` (an instruction did not decode) or
`decode_context_mismatch` (the ARM32 decode context no longer reproduced the
Listing). Malformed or incompatible input is an error.

For multiple addresses the root is `{binary, database, queries}`; `queries`
contains results in input order, including duplicate addresses. An address that
cannot be queried has `status: "error"` and a `reason`; a database or binary
error fails the command. One address retains the single-result JSON shape. The
input and database are loaded once, and discovered functions share the Listing.
Other addresses get separate Listings, and each query uses a scoped decode
context to avoid changing another result; each such address therefore costs one
more walk of the whole image. The query's Listing is seeded from the container
alone, so `unlace functions` can name entries it reports as `user_supplied`. The
Listing uses a contiguous-entry approximation and does not account for
relocations; relocatable query targets are unsupported.

Exit codes: `0` the document was written (whatever each `status`); `1` the binary
or database could not be read or loaded (a relocatable object included), the
database language differs, or the single queried address is not a decodable
entry; `2` a malformed command line, with the usage block.

## `unlace flirt make` — write FLIRT `.pat` and `.sig` files

`unlace flirt make <lib.a|*.o ...> -o <out.pat> [--sig <out.sig>] [--libname NAME] [--validate] [--collect-names FILE] [--min-size BYTES]`
writes FLIRT signatures for the functions of object files or static libraries, so
a library you have (a vendored `libz.a`, one build of a libc) can name its
functions in a stripped binary:

```
$ unlace flirt make libthree.a -o three.pat --sig three.sig
unlace flirt make: libthree.a: 8 pattern(s)
unlace flirt make: wrote three.pat (8 pattern(s))
unlace flirt make: collision: twin_one, twin_two are not told apart; left out of three.sig
unlace flirt make: wrote three.sig (6 module(s), 1 unresolved collision(s))
$ UNLACE_FLIRT_SIGS=$PWD/three.sig unlace functions prog --option flirt on
0x401060	sum_bytes	(sub_401060)
0x4010d0	wrap_mix	(sub_4010d0)
```

`-o` is the `.pat` text, one line per function that has a global name:

```
4883EC08BE0B000000E8........4883C40883C001C3.................... 00 0000 0016 :0000 wrap_mix ^000A mix_fold
```

The fields are the first 32 bytes (`..` is a byte a relocation rewrites, or
padding past the end of a shorter function), the length and value of the CRC-16
over the fixed bytes after them, the function length, each public name as
`:0000 name`, each referenced global name as `^offset name`, and the remaining
bytes. Functions with only a local symbol, compiler-generated names and functions
with fewer than four fixed bytes in their first 32 are left out; the last are
counted on stderr. The exception is GCC's `crtstuff.c` helpers (`deregister_tm_clones`,
`register_tm_clones`, `__do_global_dtors_aux`, `frame_dummy`), which are named from
their local symbols so a `crtbegin*.o` yields them.

That needs a `crtbegin*.o` whose `.symtab` still has the helpers as local symbols. The GCC 15 crt objects on the test host (Gentoo, `/usr/lib/gcc/x86_64-pc-linux-gnu/15/`) do not: `crtbeginS.o`, `crtbegin.o` and `crtbeginT.o` carry no local function symbols and no helper names, so `flirt make` yields zero patterns from them. `crt1.o` yields `_start` and `_dl_relocate_static_pie`. Until a crt object with the helper symbols is found, the four helpers stay unnamed in the signature, and the owner decision is to keep any shipped startup signature off the default path (behind `UNLACE_FLIRT_SIGS`).

`--sig` also writes the binary signature file (format version 10, uncompressed)
that `--option flirt on` reads through `UNLACE_FLIRT_SIGS`. `--libname` sets the
library name in its header; the default is the first input's file stem. All
inputs must be objects of one architecture, format and byte order, and the header
admits the executable format they link into (ELF objects make a signature for ELF
binaries).

Functions with the same leading 32 bytes and the same CRC collide. `flirt make`
tells them apart by a tail byte (an offset after the CRC region where they all
have a fixed byte and differ), then by a referenced name (`wrap_mix` and
`wrap_sum` above are the same bytes around a call to a different function, and
the matcher accepts each only where the call goes to that name). Functions that
nothing tells apart are reported as a `collision:` line and left out of the
`.sig`; they stay in the `.pat`. Names that share a pattern and CRC in the `.pat` are also listed as a `collision in` line before the `.sig` is built; the `.pat` itself is written unchanged. Functions with the same bytes and the same name
are written once. The exit status is 0 when the files were written, 1 when an
input cannot be read or no library module is left to write (it prints `NO LIBRARY MODULES ARE FOUND`), and 2 on a usage error.

Functions below `--min-size BYTES` (default 32) are not counted by `--validate` or
`--collect-names`; they still go in the `.pat` and `.sig`, so the default output is
unchanged by the flag. `--collect-names FILE` writes the names of the counted
functions, one per line, sorted and without repeats.

`--validate` needs `--sig`. It matches each function's bytes back against the
`.sig` just written (variable bytes read as zero; the reference rounds are not run)
and prints `validate: N of M matched`, where M is the number of counted functions, then
an `unmatched:` line for each counted name no module names. It exits 1 when any
function is unmatched or any collision is left out of the `.sig`, and the functions
a collision leaves out are unmatched by construction.

## `unlace flirt inspect` — read an IDA `.sig` or `.til` file

`unlace flirt inspect <file.sig|file.til> [--limit N] [--json]` prints the header
of an IDA FLIRT signature or type library and a sample of its names, without
matching or writing anything. The file is told apart by its magic: `IDASGN` for a
signature, the TIL header for a type library; any other file exits 1.

For a type library the view gives the title, compiler, the sizes of `int`, `bool`,
`enum` and `long double`, the pointer size, and the counts and first names of its
symbols and types. `--limit 0` lists every name; `--json` prints the same fields
as one document, with `names_total` (or `symbols_total`/`types_total`) giving the
full counts.

## `unlace lumina` — IDA's Lumina function-metadata service

Lumina is IDA Pro's shared database of function metadata: a client sends a key for each function and
gets back the name, prototype and comments someone pushed for the same code. The key is the MD5 of the
function's bytes with every address operand masked out, so the same compiled function in two binaries
shares a key. `unlace lumina` computes these keys from the engine's own decode, talks to a Lumina
server, and can run one (crate `unlace-lumina`).

```text
unlace lumina hash  <binary> [--addr A].. [--json]
unlace lumina pull  <binary> --server HOST:PORT [network flags] [--addr A].. [--define-out FILE] [--assert-out FILE] [--project FILE] [--rename-named] [--json]
unlace lumina push  <binary> --server HOST:PORT [network flags] [--addr A].. [--mode override-if-better|override|keep|merge] [--hostname H] [--dry-run] [--json]
unlace lumina serve --db FILE [--bind ADDR] [--tls-cert PEM --tls-key PEM] [--json]
unlace lumina serve --db FILE --add-user NAME [--admin]
```

**Network access.** Only `pull`, `push` (without `--dry-run`) and `serve` use the network, and only
the server the command names; no other subcommand and no option of the decompiler ever connects.
`hash` and `push --dry-run` are offline.

**Network flags** (`pull`, `push`), each with an environment default so credentials stay off the
command line:

| Flag | Environment | Meaning |
|---|---|---|
| `--server HOST:PORT` | `UNLACE_LUMINA_SERVER` | The server (`[v6]:PORT` accepted). Required. |
| `--tls` | `UNLACE_LUMINA_TLS=1` | Speak TLS. Implied by `--tls-ca`. |
| `--tls-ca PEM` | `UNLACE_LUMINA_TLS_CA` | Trust these CAs instead of the webpki roots (a self-signed server, or the CA IDA ships for Hex-Rays' server). |
| `--tls-server-name N` | | Verify the certificate against `N` instead of the host dialled. |
| `--user U` | `UNLACE_LUMINA_USER` | Login name. |
| `--password-file F` | `UNLACE_LUMINA_PASSWORD` | Password: the file's first line, else the variable. There is no password flag. |
| `--license-file F` | `UNLACE_LUMINA_LICENSE_FILE` | Sent as the HELO license blob (Hex-Rays' servers want the `ida.key` contents). |
| `--license-id HEX12` | | The 6-byte license id of the HELO. |
| `--protocol N` | | HELO protocol version, 2..6 (default 6). |
| `--timeout SECS` | | Connect/read/write timeout (default 30). |

**The key.** Each function's body is the `[entry, next entry)` clip `unlace fid` uses. For each
instruction the relocation mask (IDA's `ev_calcrel`) is the value bits of every operand SLEIGH
resolves to a code or data address, or to a scalar that is flagged as an address or falls inside a
mapped section. On x86 the mask follows IDA's `pc` module: only whole bytes the operand owns (the
displacement or immediate, not a shared ModRM byte), and no mask on a branch whose targets stay inside
the function. Trailing padding the clip runs into (x86 `int3`/`nop` forms, AArch64 `nop`, zero
bytes) is left out, as IDA leaves it outside the function. The key is `MD5(bytes & !mask ‖ mask)`
over the whole body, the order libida's `calc_func_metadata` feeds MD5. IDA builds its mask from each processor
module's own rules, so unlace's keys match IDA's only where both masked the same operands; between
unlace runs (and so on a server unlace users share) they always agree.

**`pull`** hashes every function (or each `--addr`), asks the server for all keys in batches of
4096, and reports each hit. It applies nothing by itself; it writes the files the other subcommands
already read:

- `--define-out FILE`: a `--define-function` file, one `0xADDR=name` line per function the binary
  leaves unnamed (`sub_*`), or every hit with `--rename-named`. Names containing whitespace or `#`
  are left out (the file grammar cannot carry them).
- `--assert-out FILE`: an `--assert` file of `prototype NAME DECL` lines, for each hit whose metadata
  holds a function type unlace can read (IDA type strings: scalars, pointers, named
  typedef/struct/union/enum references, the usual calling conventions; arrays, function pointers and
  type-library ordinals are refused) and whose name is a C identifier.
- `--project FILE`: the same `function 0xADDR=name` and `prototype` directives, stored in an
  `unlace project` file (which must be bound to this binary; see `unlace project init`), so every
  later `--project FILE` run applies them.

```sh
unlace lumina pull ./a.out --server lumina.local:65432 --define-out names.txt --assert-out protos.unlace
unlace decomp_all ./a.out --define-function @names.txt --assert @protos.unlace --json
```

**`push`** sends every function the binary names itself (a symbol, not a `sub_*` placeholder) with
an empty metadata blob, under the chosen `--mode` (the server's override rule; default
`override-if-better`). It sends the input's MD5, its file name (never the path), `<name>.unlace` as
the database name and `--hostname` (default `unlace`). Exit 1 when the server refused any function.

`--share-policy FILE` is required for a push that sends anything: without it the push is refused before any network use (`--dry-run` still previews, sending nothing). The flag applies a sharing policy before anything is sent.
The file has one directive per line: `sharing on|off` (default off), `anonymize on|off` (default on) and
`allow <SHA-256 of the input, 64 hex digits>`. The push is refused, with no network use, unless `sharing on`
and the input's SHA-256 is listed. With `anonymize on` the hostname is sent as `anonymous` instead of
`--hostname`, and the file name as `anonymous` (the database name becomes `anonymous.unlace`). The login name is
also sent as `anonymous`, so the server must accept that login; without `anonymize on` the configured `--user` is sent.

**`serve`** runs a server over a sqlite database (created if missing), bound to `--bind` (default
`127.0.0.1:65432`), with TLS when given `--tls-cert`/`--tls-key` (PEM). It answers `HELO`,
`PULL_MD`, `PUSH_MD`, `GET_POP`, `GET_LUMINA_INFO` and, for administrators, `SHOW_HISTORY`, `DUMP_MD` and `GET_LUMINA_STATS`; every other
packet gets `RPC_FAIL`. With no user in the database it is open: anyone may pull and push, nobody is
an administrator. `--add-user NAME [--admin]` adds a login (password from `--password-file` or
`UNLACE_LUMINA_PASSWORD`) and exits; from then on every client must log in. Every push is kept in a
history table. At most 64 connections are served at once; an idle one is dropped after 5 minutes.
The server runs until killed.

### The JSON documents

All are objects. Addresses and hashes are hex strings.

- `hash --json`: `{binary, input_md5, language, functions: [{address, name, named, size,
  instructions, hash}], skipped: [{address, reason}]}`. `named` is true when the name is the
  binary's own; `reason` is `no_instructions`, `mask_failed` or `not_a_function` (an `--addr`
  that is no function entry).
- `pull --json`: `{binary, server, tls, protocol_version, session, functions_hashed,
  functions_skipped, matched, matches: [{address, current_name, named, hash, size, name, remote_size,
  size_matches, popularity, prototype, calling_convention, comment, repeatable_comment,
  metadata_keys, metadata_malformed, rename, declare}], define_out, assert_out, renames_written,
  prototypes_written, project, project_directives}`. `session` is the server's user object (`{username, license_name, is_admin,
  features}`, `null` below protocol 5). `prototype` is the declaration under the name the function
  will carry; `rename`/`declare` say whether the hit went into `--define-out`/`--assert-out` (and `--project`).
  `metadata_keys` names the chunks the blob holds (`type`, `function_comment`, `comments`,
  `frame`, `operands`, ...).
- `push --json`: `{binary, server, tls, session, dry_run, mode, functions_hashed, pushed, added,
  updated, failed, functions: [{address, name, hash, size, result}]}`. `result` is `added`,
  `updated`, `bad_pattern`, `not_found`, `error` or `not_sent` (dry run); `server` is `null`
  when nothing was sent.
- `serve --json`: one line `{event: "listening", bind, tls, db, users, open}` once the socket is
  bound (`bind` is the real address, so `--bind 127.0.0.1:0` reports the port chosen), or
  `{event: "user_added", user, admin, db}` for `--add-user`.

Exit status: 0 on success, 2 on a usage error, 1 when the binary cannot be loaded, the server cannot
be reached or refuses the login, or a push was refused.

## `unlace sql` — SQL over a binary, a project or an IDA database

`unlace sql <input> <SQL>` runs one read-only SQLite statement over the analysis of `<input>`,
in the tables `unlace idb export-sqlite` writes (idb-rs's schema, "The analysis tables" below).
`<input>` is a binary, a project file (`.unlace`), an IDA database (`.idb`/`.i64`) or an SQLite
file an export wrote, so one query runs on unlace's facts and on IDA's alike. The command is
modelled on `codegraph sql`: the statement is the last argument (`-p/--path <input>` names the
input as an option instead; `-` reads the statement from stdin, `@FILE` from a file).

```
unlace sql <input> <SQL> [-l|--limit N] [--timeout S] [--refresh] [--decompile-all]
                         [--project FILE] [-j|--json|--jsonl]
unlace sql <input> --schema [--json]
```

**Tables are built on first use and reused after that.** Nothing needs to be prepared by hand:

- a binary: its project file (`--project FILE`, else `<binary>.unlace` beside it, else
  `$XDG_CACHE_HOME/unlace/projects/<sha256>.unlace` when that directory is not writable) is
  created when missing, and the analysis tables are written when they do not come from this
  build, these options and the project's overrides (the key `project analyze` uses, so either
  command keeps the other's tables). Nothing is decompiled: on `/usr/bin/ls` the first query
  spends 0.24 s building the tables, and later queries answer in about 50 ms;
- a project file: the same, for the binary it is bound to when that file is still at its
  recorded path (else, or when it is bound to an IDA database as `idb import` binds it, the
  stored tables are read as they are and `decompile()` returns the stored `pseudocode`);
- an IDA database: exported into `$XDG_CACHE_HOME/unlace/idb-sqlite/<sha256>.sqlite` (the
  database's own hash), again when another build wrote that file;
- any other SQLite file: read as it is.

`--refresh` rebuilds the cached tables; `--decompile-all` runs `project analyze` (every function decompiled and
stored), which fills `pseudocode`.

**Read-only.** The connection is opened read-only and `query_only`, and a statement SQLite does
not report as read-only (`INSERT`, `DELETE`, `CREATE`, `ATTACH`, ...) is refused before it runs,
as `project query` refuses it. One statement per call. `-l/--limit N` stops after N rows (default
1000, `0` for all). A cut result still exits 0: stderr notes it and `--json` sets `truncated`.
`--timeout S` interrupts the statement after S seconds (default 60, `0` for none) and exits 1
with the reason on stderr. SQLite stops only between steps, so a `decompile()` or `disasm()`
call already running finishes first; a query that decompiles many cold functions can overrun
the timeout by one function's decompile.

**Tables, views, functions.** The tables are `meta`, `segments`, `functions`, `function_chunks`,
`names`, `comments`, `imports`, `exports`, `heads`, `strings`, `xrefs` and `pseudocode`; an IDA
export also has its `netnodes`, `til_*` and `*_fts` tables, a project file its override and cache
tables (its own `functions` and `comments` as `main.functions` and `main.comments`, since the
analysis takes those names). On top of them, as temporary views:

| view | rows |
|---|---|
| `calls(site, caller_ea, caller, callee_ea, callee, thunk)` | every call xref (`call_near`/`call_far`), with the function holding the site and the callee's function or symbol name. A call to an IDA thunk (a PLT stub such as `.setlocale`, or a `j_` jump) is followed through its jumps and pointer slots: `callee` is the function or import it ends in (`setlocale`), `thunk` the thunk's own name; `thunk` is NULL for any other call. unlace's own analysis already names a PLT stub after its import |
| `string_refs(string_ea, text, site, func_ea, func)` | every xref to a string's address, with the function holding the site (NULL for a reference from data) |

and these SQL functions:

| function | returns |
|---|---|
| `decompile(func)` | a function's C (by name, by integer address or `'0x...'`), exactly as `unlace decompile <binary> <func> --project <project>` prints it, read from and stored in that command's decompile cache, so a query pulls code only for the rows it selects and a second query is a cache hit. NULL (with a note on stderr) when it fails. On an IDA export, the stored `pseudocode` row |
| `disasm(addr [, n])` | `unlace disassemble <binary> <addr> --count n` (default 16); NULL without a binary |
| `demangle(name)` | the demangled C++/Rust/Swift/MSVC symbol, or the name unchanged |
| `hexaddr(addr)` | `'0x...'` text (SQLite's own `hex()` hex-encodes bytes, so it is left alone) |
| `addr(text)` | an integer address from `'0x...'`/decimal text, or the start of the function (else the symbol) of that name |

`unlace sql <input> --schema` lists every table and view the statement can name, with its
columns read from the live schema, and every function (`--json`:
`{tables:[{name, description, columns}], views:[...], functions:[{name, args, description}]}`).
Views and functions are registered from one table each, `crates/unlace-cli/src/sql/views.rs
(VIEWS)` and `crates/unlace-cli/src/sql/functions.rs (FUNCTIONS)`: a new analysis (Swift
metadata, emulated strings) adds its row there and `--help`, `--schema` and this list pick it up.

**Output.** One column prints each value as it is, one per line (so `decompile()` reads as C);
several columns print an aligned table under a header, or one `column: value` block per row
when a value spans lines. NULL prints empty. `--json` is `{columns, rows:[{column:value}],
truncated}` (a repeated column name is numbered `name_2`), `--jsonl` one row object per line.
Addresses are SQLite integers; `hexaddr()` or `printf('0x%x', ea)` prints them.

```bash
# which functions reference a string matching X
unlace sql ./fauxware "SELECT DISTINCT func, text FROM string_refs WHERE text LIKE '%admin%'"
#   func      text
#   accepted  Welcome to the admin console, trusted user!

# the call path from main to strcmp
unlace sql ./fauxware "WITH RECURSIVE path(func, route, depth) AS (
    SELECT 'main', 'main', 0
    UNION
    SELECT c.callee, p.route || ' -> ' || c.callee, p.depth + 1
    FROM path p JOIN calls c ON c.caller = p.func
    WHERE p.depth < 8
      AND instr(' -> ' || p.route || ' -> ', ' -> ' || c.callee || ' -> ') = 0)
  SELECT route FROM path WHERE func = 'strcmp' ORDER BY depth LIMIT 1"
#   main -> authenticate -> strcmp

# everything reachable from main, by depth
unlace sql ./fauxware "WITH RECURSIVE r(func, depth) AS (SELECT 'main', 0
    UNION SELECT c.callee, r.depth + 1 FROM r JOIN calls c ON c.caller = r.func WHERE r.depth < 10)
  SELECT func, min(depth) FROM r GROUP BY func ORDER BY 2, 1"

# the C of every function that calls strcoll (only those are decompiled)
unlace sql /tmp/ls "SELECT decompile(caller_ea) FROM calls WHERE callee = 'strcoll' GROUP BY caller_ea"

# the same questions of IDA's analysis: the .i64 is exported once, keyed by its hash
unlace sql ./cat.i64 "SELECT caller, count(*) FROM calls WHERE callee = 'setlocale' GROUP BY caller"
unlace sql ./cat.i64 "SELECT func, count(*) n FROM string_refs WHERE func IS NOT NULL
  GROUP BY func ORDER BY n DESC LIMIT 5"

# the largest functions, their first instructions, demangled names
unlace sql ./a.out "SELECT hexaddr(start), demangle(name), end - start AS size FROM functions
  ORDER BY size DESC LIMIT 10"
unlace sql ./a.out "SELECT disasm(start, 4) FROM functions WHERE name = 'main'"
```

On `/usr/bin/ls` (dev build): the first query (project created, 421 functions and 8,167 xrefs
stored) takes 1.0 s, a warm `count(*)` 0.05 s, the `calls` group-by 0.04 s; two cold
`decompile()` rows 1.9 s and the same query warm 0.1 s. `unlace project query FILE <SQL>` is
unchanged; `unlace sql FILE <SQL>` is the same statement with the idb-rs names, the
views and the functions.

## `unlace project` — the project file

A project file is a SQLite database of overrides for one binary, the durable form of `--assert`
(`docs/project.md` is the design). `--project FILE` on `decompile` and `decomp_all` applies it:
its rows go in as `--assert` directives ahead of the command line's own, which still win, and each is
reported in the run's `assertions` array.

```bash
unlace project init ./a.out                       # creates ./a.out.unlace, bound to the SHA-256
unlace project set ./a.out.unlace 'function 0x401000=main' \
    'prototype main int main(int argc,char **argv)' 'name main::v2 credbuf' 'bookmark 0x401000 start'
unlace project set ./a.out.unlace @overrides.unlace # an --assert @file, one directive per line
unlace decompile ./a.out main --project ./a.out.unlace
unlace project list ./a.out.unlace                # the directives decompile applies
unlace project query ./a.out.unlace "SELECT printf('0x%x', address), name FROM functions" --json
unlace project analyze ./a.out                    # also stores the analysis tables (below)
unlace project query ./a.out.unlace --analysis "SELECT printf('0x%x', start), name FROM functions"
unlace project unset ./a.out.unlace 'name main::v2'
unlace project export ./a.out.unlace -o a.out.project.json   # canonical JSON, for git
unlace project import ./a.out.unlace a.out.project.json [--replace]
```

| command | does | `--json` document |
|---|---|---|
| `init <binary> [-o FILE] [--force]` | create the file (default `<binary>.unlace`); `--force` replaces one | `{project, binary:{sha256,path,size}, schema_version}` |
| `schema` | every table and column with a one-line description (no file needed) | `{schema_version, tables:[{name, key:[column], description, columns:[{name, type, description}]}]}` |
| `set FILE <directive\|@file>...` | store directives, all or none; each is checked against the `--assert` grammar first | `{project, stored:[directive]}` |
| `unset FILE <directive>...` | remove what a directive sets (its value may be left off) | `{project, removed}` |
| `get FILE <table> <key>` | one row: an address for `functions`/`data`/`patches`/`bookmarks`, `<kind> <target>` for `assertions`, the stored text otherwise | `{columns:[name], rows:[{column:value}]}` |
| `list FILE [<table>]` | no table: every override as the directive it applies; a table: its rows | `{project, binary, directives:[directive]}`, or `{columns, rows}` |
| `query FILE <SQL> [--analysis]` | any read-only SQL: a statement that could write is refused before it runs; `--analysis` makes `functions` and `comments` the analysis tables (below). `unlace sql FILE <SQL>` (above) runs the same statement with those names by default, plus the views, functions, row limit and timeout | `{columns, rows}` |
| `export FILE [-o OUT]` | canonical JSON: sorted, hex addresses | the export itself: `{format:"unlace-project", schema_version, binary, functions, prototypes, locals, types, data, comments, callsites, patches, bookmarks, assertions}` |
| `import FILE <JSON> [--replace]` | write an export back; refuses another binary's | `{project, imported, replaced}` |

`get`, `list` and `query` also take `--jsonl`: one JSON object per line instead of one document, a row as `{column:value}` (keys in the query's column order) or, for a plain `list`, `{directive}`. In `{columns, rows}` each row is an object keyed by column name; an integer is a JSON number (an address above `i64::MAX` is negative: select
`printf('0x%x', address)`), text is a string, a blob is a hex string and NULL is `null`. Without
`--json`, rows print tab-separated under a header line. `bookmark <addr> <title>` is the one
project-only directive: it is stored and listed, never sent to the engine. Writers can run at the same
time: each command is one transaction, and the later of two writes to the same key wins.

**The decompile cache.** With a project file in effect (`--project FILE`, or `<binary>.unlace`
beside the binary), a text `unlace decompile` of one function is cached in it. A cached result is
reused until a directive it can depend on changes: its function's own directives, those of the
functions it reaches by call, tail jump or taken address, an entry declared in one of their
bodies, a name that collides with one it prints, and every `typedef`, `data`, `bytes`,
`readonly`, `volatile`, `register` and unqualified local directive (`docs/project.md`, "What a
cached function depends on"). So `project set FILE 'function 0x4006fd=deny_access'` re-decompiles the callers
of `0x4006fd` and keeps the rest. A project that is only beside the binary applies no directives,
so editing it keeps every cached result. `--no-cache` neither reads nor writes the cache.
`--verify-cache` decompiles again on a hit and exits 1 if the cached text differs; stderr says
`cache hit, identical to a fresh decompile` or `cache miss, decompiled`.

### The analysis tables

`unlace project analyze` also stores unlace's own analysis of the binary in the tables and columns
`unlace idb export-sqlite` writes for an IDA database (idb-rs's schema, below), so a query written
for an IDA export runs on unlace's analysis without loading the binary again. The rows come from
the program the run already loaded and from the code paths of the commands that print the same
facts:

| table | rows |
|---|---|
| `meta(key, value)` | `input_file`, `input_file_size`, `input_file_sha256`, `processor` (the SLEIGH language), `format`, `entry_point`, `producer`, and the run: `unlace_build`, `analysis_options`, `analyzed_at` |
| `segments(start, end, name, class, perm, bitness, type, ...)` | the loader's allocated sections (its segments when it has none); `class` is `CODE`/`DATA`/`CONST`/`BSS`, `perm` comes from the loader's code and read-only flags |
| `functions(start, end, name, dummy_name, ...)` | what `unlace functions` lists, at the addresses it prints; `end` is the inventory extent; `dummy_name = 1` for a generated `sub_` name |
| `names(ea, name, aflags, is_public, is_weak)` | functions with a non-generated name (`is_public`/`is_weak` from the symbol binding), then data symbols |
| `imports(module, ea, name, ordinal)` | the image's imports; `ea` is the function entry that stands for the import (PLT stub, IAT slot), `module` is NULL on ELF |
| `exports(ea, name, forwarded, prototype)` | the image's exports, plus the entry point |
| `strings(ea, len, width, layout, text, encoding, section)` | what `unlace strings` lists (`encoding = 'ascii'`) and what `--encoding utf16` adds; `layout` is `TerminatedChar`, NULL for a run ended by another byte |
| `xrefs(frm, "to", type, type_name, is_code, user, kind)` | every edge of the reference walk `unlace xrefs` answers from, and its data-held `pointer` rows; `type`/`type_name` are IDA's (`17 call_near`, `19 jump_near`, `1 offset`, `3 read`, `2 write`), `kind` is `unlace xrefs --kind`'s word |
| `pseudocode(ea, name, text)` | a view: the latest stored run's C |
| `function_chunks`, `comments`, `heads` | present and empty: unlace records no tail chunks, writes no comments and keeps no per-item map |

The IDA-only columns (`flags`, `frame`, `aflags`, `ordinal`, `forwarded`, ...) are NULL, and the
IDA-only tables (`netnodes`, `segment_strings`, `function_regvars`, the `til_*` tables) are absent.
The project's own `functions` and `comments` tables hold directives, so the analysis ones are
stored as `analysis_functions` and `analysis_comments`; with `--analysis`, `project query` shows
them as `functions` and `comments` (the directive tables stay reachable as `main.functions` and
`main.comments`). A query without `--analysis` that names an idb-rs column of `functions` says so.
`unlace project schema` describes every column.

Collecting and writing them costs 0.43 s of an 80 s whole-binary run on `/usr/bin/ls`, and
42.6 s (the reference walk) and 29.6 MB on a 15 MB executable with 400,000 references
(`docs/project.md`). A rerun under the same options by the same build keeps them; `--refresh`
writes them again, and `project analyze --no-tables` leaves them out. A whole-binary edge list is not `unlace xrefs --from`'s
answer: `--from` leaves out branches inside the function's own body.

```bash
F=./a.out.unlace
unlace project query $F --analysis "select printf('0x%x', start), name from functions where dummy_name = 0"
# who calls a function: unlace xrefs --to authenticate
unlace project query $F --analysis "select printf('0x%x', x.frm), x.kind from xrefs x
  join functions f on f.start = x.\"to\" where f.name = 'authenticate'"
# what main references: unlace xrefs --from main
unlace project query $F --analysis "select printf('0x%x', x.\"to\"), x.kind from xrefs x
  join functions f on x.frm >= f.start and x.frm < f.end where f.name = 'main'
  and not (x.kind = 'jump' and x.\"to\" >= f.start and x.\"to\" < f.end)"
# which functions use a string
unlace project query $F --analysis "select s.text, f.name from strings s join xrefs x
  on x.\"to\" >= s.ea and x.\"to\" < s.ea + s.len join functions f
  on x.frm >= f.start and x.frm < f.end where s.text like '%password%'"
unlace project query $F "select module, name, printf('0x%x', ea) from imports order by name"
unlace project query $F "select name, text from pseudocode where text like '%strcmp%'"
```

## `unlace idb` — IDA databases (`.idb`, `.i64`)

`unlace idb` reads an IDA database with `crates/unlace-idb` (no IDA needed; IDA 5 through 9.5
formats, 32- and 64-bit, zlib or zstd compressed; a port of idb-rs's readers) and turns what the analyst recorded there into the
`--assert` vocabulary, so it reaches the engine the way any project row does.

```sh
unlace idb info target.i64 --json              # processor, SLEIGH target, input hashes, segments, counts
unlace idb list target.i64 functions --jsonl   # or segments | names | comments | types | entries
unlace idb import target.i64 --binary ./target # store it in ./target.unlace, bound to ./target
unlace idb export-sqlite target.i64 target.sqlite  # every table below, queryable with sqlite3
unlace decomp_all ./target --project ./target.unlace --json
```

| command | does | `--json` document |
|---|---|---|
| `info <db>` | the database-wide facts | `{path, processor, target, address_bits, bitness, big_endian, version, file_format, compiler, input:{file,size,crc32,md5,sha256}, image_base, segments:[{start,end,name,class,perms,bitness,kind}], counts:{functions,named,typed,noreturn,library,names,comments,types,entry_points}, errors}` |
| `list <db> [<kind>]` | one kind of record, `functions` by default; `--jsonl` prints one per line | `{kind, records:[...]}`; a function is `{start,end,name,named,noreturn,library,thunk,prototype,comment,tails}` |
| `import <db> [--project FILE \| --binary BIN] [--no-types] [--no-comments] [--force]` | store the knowledge in a project file (below) | `{project, binary, target, stored, counts, noreturn, skipped_count, skipped:[{record,reason}]}` |
| `export-sqlite <db> <out.sqlite> [--force] [--pseudocode-dir DIR \| --pseudocode-project FILE] [--json\|--jsonl]` | write the database to SQLite in idb-rs's schema (below); prints rows per table | `{path, output, tables:{<table>:rows}, errors:[{table,count,example}]}` |

`target` is the SLEIGH language id IDA's processor maps to (`metapc` → `x86:LE:{16,32,64}`, `ARM` →
`ARM:LE:32:v8` or `AARCH64:LE:64:v8A`, `mipsl`/`mipsb`, `ppc`, `sparcb`, `riscv`, `68K`, `8051`, `avr`,
`tricore`, `sh4`, `hppa`, `z80`, `m6502`, `msp430`, `xtensa`, `v850`); `null` when there is no mapping.

**Where `import` writes.** `--project FILE` adds to an existing project. Otherwise it creates (or
adds to) `<BIN>.unlace` bound to `--binary BIN`, or with neither `<db>.unlace` bound to the database
file itself. The database records the SHA-256 of the file IDA loaded; a project bound to a binary
with another hash is refused unless `--force`.

**What it stores**, as the directives `unlace project set` would (each is checked against the
`--assert` grammar first; one that does not parse is listed in `skipped`):
- every local type as `typedef <declaration>` (`--no-types` leaves them out);
- every function as `function <start>[-<end>][=<name>]`: the end of the entry chunk unless the
  function has other chunks, the name unless IDA only has a dummy (`sub_…`) one;
- every prototype IDA holds as `prototype <start> <declaration>`, and every function IDA marked
  no-return as `noreturn <start>`;
- every data item with a name that is not a dummy, or a type IDA applied, as `data <addr>
  <declaration>`: the applied type, else one of the item's own kind and size (`unsigned int`,
  `unsigned char[16]`); a string literal is left to unlace, which prints the literal, and so is
  an item of IDA's synthesized extern segment;
- the standard C library types those declarations name and the database does not define
  (`size_t`, `FILE`), from unlace's built-in type library for the platform
  (`crates/unlace-console/typelib/*.ktl`: a PE's Windows API, else Linux's C library), as
  `typedef` directives ahead of the first one that uses them (a record as a record of unknown
  members, which a pointer to it still names);
- the function comments, the regular and repeatable comments inside functions and the comments
  the analyst put in the Hex-Rays output, as `comment <addr> <text>`, one line per address
  (`--no-comments` leaves them out). A comment that is one identifier is the argument name IDA
  writes beside each typed call's setup and is left out;
- the analyst's Hex-Rays call prototypes as `callproto <func>::<call> <declaration>`, Hex-Rays
  number formats and IDA operand representations as `format <func>::<addr> hex|dec|oct|bin|char`
  (Hex-Rays' first; of IDA's only `dec`, `oct`, `bin` and `char`, since IDA marks ordinary
  immediates `hex` itself; an enum or structure-offset form is listed in `skipped`), the one
  target an analyst gave an indirect call (a user code xref, IDA's own finding none) as `callee
  <func>::<call> <target>` (several targets are listed in `skipped`), and patched bytes (`$
  patches`) as `bytes <addr> <hex>` runs of the database's current bytes.

- the named, typed members of each stack frame below the stack pointer at entry as
  `stack <func>::<offset> <declaration>`: not the return address, saved registers or arguments.
  IDA 9 lays a frame out as a record at stated offsets (`NSUP_FRAME`); IDA 8 and older keep it
  as a structure, the node `func_t::frame` names, whose `M` supvals list each member's node
  (named `$ F<func>.<name>`, typed like an address), its start as the distance from the previous
  member's end, its size, flags and properties; a typed member whose size is a multiple of its
  type's is that many of it (`_BYTE[4]`). A member whose type only gives its width is left out
  under IDA's own name (`_QWORD var_178`) and stated at its width under a name the analyst gave
  it (`unsigned char flag_b`). A member named like a positional argument (`a5`, the argument
  whose value the slot keeps) is left out: the prototype names it. The offset is the member's frame offset − `frsize` − `frregs`.
  Register variables (`regvar_t`)
  have no directive and are listed in `skipped`. `import` lists in `skipped` any directive the
  project file cannot store, which a direct decompile of the database still applies;
- the analyst's Hex-Rays variable edits on the local Hex-Rays keys them by, its storage and the
  instruction that defines it (`<func>::<addr>@<storage>`, see `name` above): a rename as
  `name`, a retype as `type` (after the `name`, so the name holds where unlace gives the
  variable another width and refuses the type), Hex-Rays' split/no-merge/no-propagate marks
  as `split`/`isolate`/`noprop`, and a variable comment as `comment <def> <name>: <text>`.
  `<addr>` is the start of the instruction holding Hex-Rays' definition address, which Hex-Rays
  records one byte into the instruction for most variables (read from the database's item
  flags). Registers are Hex-Rays micro-registers, mapped to processor registers of the
  variable's width on x86 and x86-64 only (`unlace_idb::micro_register`); a stack slot is made
  relative to the stack pointer at entry (Hex-Rays offset − its stack delta − `frsize` −
  `frregs`) and carries the variable's width when its type gives one (`[stack,-0xc8]` when
  not). Hex-Rays recomputes the stack delta at each decompile, so the one saved with the edits
  can be stale; the delta of the saved one and none that puts more of the variables on frame
  members is used. An argument (Hex-Rays saves it as defined at the entry or the byte before),
  a merge of two variables, and a location on another processor are listed in `skipped`.

Hex-Rays keeps each function's user data on a netnode of its own, named by altval 2 of the
function's address netnode (`.research/ida-internals/idb-user-data.md`); `unlace-idb` reads its
variables, comments, number formats and call prototypes.

The types are decoded by unlace's own TIL reader (`unlace_analysis::protos::unlace_til`, the one
`--option typelib` uses): the local types come from the database's type library section, rendered as
C (a record as its definition, anything else as a `typedef`, an enum as its integer), and each
prototype from the type string IDA keeps beside the function, with named types resolved through
that library, then unlace's built-in one, and the function named by its C identifier (the
directive binds by address). A `__usercall` or `__userpurge` prototype (and call prototype) is
spelled in IDA's dialect with every location IDA stored, `long long __usercall f@<rax>(long long
a@<rcx>, int b@<^8>, char c@<ch>)`, register pairs as `@<rdx:rax>` and scattered values as
`@<0:r8d, 4:^16.4>` (`unlace_idb::usercall` reads the locations out of the type string, the TIL
renderer spells the rest, and register numbers are named per processor: x86, ARM/AArch64, MIPS,
PowerPC, RISC-V). A type C cannot spell here (a 128-bit integer, a location in memory, a named
type neither library defines) is left out and listed in `skipped`. A `.til` of format 0x13 or
later (newer than unlace_til reads) contributes no types. IDA's no-return flags are stored as
`noreturn <entry>` directives and listed in `noreturn`.

### Exporting a database to SQLite

`unlace idb export-sqlite target.i64 target.sqlite` writes the database in the schema of idb-rs's
`idb-tools export-sqlite` (same table and column names), so a query written for one runs on the
other's output. `unlace project analyze` writes unlace's own analysis in the same tables, and
`unlace project query FILE --analysis` runs such a query on it (`unlace project`, "The analysis
tables"). It refuses to replace an existing file unless `--force`, and refuses an output
that is the input. The file is built under a temporary name beside the output and moved over it
only when complete, so a failed export leaves the old file. The rows come from
`unlace_idb::Records` (`crates/unlace-idb/src/records.rs`); the writer is
`crates/unlace-cli/src/idb/export_sqlite.rs`.

| table | rows |
|---|---|
| `meta(key, value)` | `bitness` (address width), `processor`, `idb_version`, `netdelta`, `ida_info`, the input file's name, size, CRC32, MD5, SHA-256, `image_base`, and the database's creation version, time, open count and seconds open, `c_header_path`, `c_predefined_macros` |
| `segments(start, end, name, class, perm, bitness, type, align, comb, selector, flags, orgbase, color)` | one per `$ segs` record; `perm` is `rwx` with `-`, NULL when IDA records none; `bitness`/`type`/`align`/`comb`/`flags` are idb-rs's names (`S64Bits`, `Code`, `RelPara`, `Pub`, `SegmentFlag(LoaderCreated)`) |
| `segment_strings(idx, name)` | the `$ segstrings` table segment names and classes index |
| `functions(start, end, name, dummy_name, flags, flags_text, frame, frsize, frregs, argsize, fpd, tailqty, pntqty, regvarqty, llabelqty, color, prototype)` | each function's entry chunk; `name` is `sub_<HEX>` with `dummy_name = 1` when IDA holds none |
| `function_chunks(start, end, owner, flags)` | each tail chunk and the function that owns it |
| `function_regvars(func, start, end, register, name, comment)` | registers renamed over a range |
| `names(ea, name, aflags, is_public, is_weak)` | every address the NAM section lists |
| `comments(ea, kind, line, text)` | `function`, `function_repeatable`, and on items `regular`, `repeatable`, `anterior`/`posterior` (with the line) |
| `imports(module, ea, name, ordinal)` | `$ imports`: each module netnode's names by address and ordinals |
| `exports(ea, name, forwarded, prototype)` | `$ entry points` entries that have an address and a name |
| `heads(ea, size, flags, kind, data_type)` | every code and data item from the ID1/IDAS/ID2 flags |
| `strings(ea, len, width, layout, text)` | string-literal items, decoded by their `NALT_STRTYPE` width |
| `xrefs(frm, "to", type, type_name, is_code, user)` | the `x` (code) and `d` (data) netnode tags of mapped addresses |
| `netnodes(key, value, node, tag, idx, subkey)` | every ID0 entry, its key split when it is a netnode key |
| `tils`, `til_types`, `til_members`, `til_enum_values`, `til_symbols`, `til_macros`, view `types` | the database's local types |
| `pseudocode(ea, name, text)` | empty unless `--pseudocode-dir DIR` names a Hex-Rays dump (one `.c` file per function whose first line is `// <name> @ 0x<ea>`) or `--pseudocode-project FILE` names a project whose latest `unlace project analyze` run supplies unlace's own output, one row per function at its byte address |
| `export_errors("table", count, example)` | items that did not decode, per table, with the first message |

Indexes cover the address and name columns, and `pseudocode_fts`, `til_types_fts` and
`til_symbols_fts` are FTS5 tables over the text columns.

```sh
sqlite3 target.sqlite "select printf('%#x', start), name from functions order by start"
sqlite3 target.sqlite "select printf('%#x', frm), type_name from xrefs x join functions f on x.\"to\" = f.start where f.name = 'main'"
sqlite3 target.sqlite "select module, name, ordinal from imports order by module, name"
sqlite3 target.sqlite "select printf('%#x', ea), text from strings where text like '%usage%'"
sqlite3 target.sqlite "select * from export_errors"
```

**Against idb-tools.** On `cat.i64`, `gcc.i64`, `MultiArch.i64`, `FlawedGrace.idb` and
`func_comment.idb`, every row of `segments`, `segment_strings`, `functions` (but `prototype`),
`function_chunks`, `function_regvars`, `names`, `comments`, `imports`, `exports` (but
`prototype`), `heads`, `strings`, `xrefs`, `netnodes`, `meta` (but `ida_info`), `til_types`
(name, ordinal, kind), `til_members` (name, index) and `til_symbols` (name, value) is the same as
idb-tools 3ccdf96 writes. Where they differ:
- `meta.ida_info` is the debug form of each tool's own root-record struct.
- `prototype` and the `decl` columns are rendered by unlace's TIL reader, not idb-rs's: a
  prototype that names a type the database's type library does not define (`size_t`, `FILE`),
  or puts arguments in named registers, is NULL, so fewer are filled (on `cat.i64` 62 of 209
  against 148), and the text can differ (no `__noreturn`).
- unlace's TIL reader keeps no enum members, macros, member offsets or sizes, or storage
  classes: `til_enum_values` and `til_macros` are empty, and `til_types.size`, the `til_members`
  layout columns and `til_symbols.sclass` are NULL.
- `pseudocode` is filled only from `--pseudocode-dir` or `--pseudocode-project`; unlace does not
  decompile during the export. A project function stored as a failure, and a project bound to a
  file other than the one the database was made from, are each counted in `export_errors`:

  ```sh
  unlace project analyze ./target            # target.unlace, every function
  unlace idb export-sqlite target.i64 target.sqlite --pseudocode-project target.unlace
  ```
- `meta.input_file` stops at its NUL; idb-tools keeps the terminator.
- A Pascal string's `text` leaves out its length prefix and stops at the stated length, and wide
  strings of a big-endian database are read big-endian; idb-tools decodes both as little-endian
  C strings. (None of the five databases has either.) A string item longer than 1 MiB is read to
  its first 1 MiB and counted in `export_errors`.
- A malformed `$ imports` module or ordinal value, a register-variable string longer than its
  record, or a segment that wraps the address space is counted in `export_errors`; a database
  without `$ entry points` has no exports and no error.
- On a database without `$ segstrings` (older than IDA 7), segment names come from the per-index
  name netnodes, where idb-tools leaves them NULL.

### Decompiling a database directly

`decompile`, `functions` and `map` take a database in place of the binary:

```sh
unlace decompile target.i64 main                   # text; by name, from the database's function list
unlace functions target.i64 --json
```

When the file the database was made from sits beside it, named as the database
without its extension (`target` for `target.i64`) or as IDA recorded the input,
and its size and SHA-256 are the ones the database recorded, that file is
decompiled, with the database's local types, functions and prototypes as
`--assert @FILE` in a temporary file. The binary's own symbols, relocations and
unwind tables then take part, which a load of the database's bytes does not
have. A function in IDA's synthesized `extern` segment has no bytes in the
file; its prototype and no-return flag bind to the import of that name instead.
A function named by the C spelling of its IDA name (`foo_bar` for `foo.bar`),
in `--functions` or as the function `decompile` takes, selects by its entry.
One line on stderr says so:
`[unlace idb] target.i64: decompiling ./target (the file the database was made from, same SHA-256) with the database's 378 directives; --raw-database loads the database's segments instead`.
The file is used only when it is an object the loader parses itself (ELF, PE,
Mach-O and the like, not headerless firmware) and every segment of the database
but `extern` lies in one of its segments or sections (IDA did not rebase the
image), and not when `--project` names a project bound to the database itself.

Otherwise, or with `--raw-database`, the front end (`crates/unlace-cli/src/rawfront.rs` →
`crate::idb::prepare_args`) turns the database into a raw load: its segments' bytes (bytes IDA
does not hold read as zero) mapped at their addresses with their rights (`--raw-image`, `--base`
the lowest segment), `--target` from the processor (an explicit `--target` wins), an `--entry`
per function (not for `decompile`, which selects one), `--functions` names rewritten as
`--addr`es, and the same directives (comments are left out of a direct load; import them into a
project for that). IDA's no-return flags are applied to the loaded program after the analysis
commit. One line on stderr says what was loaded:
`[unlace idb] target.i64: metapc 64-bit as x86:LE:64:default, 23 segments, 209 functions, 378 directives`.
An address inside a function the database knows, rather than its entry (an xref's source is an
instruction), is decompiled from there as asked, with a note naming the function and its entry.
`decompile` of a raw-loaded database always runs in-process (text or `--json`), so `--raw`,
`--regions`, `--trace`, `--kassert` and `--decomp-dbg` are refused, and `--jobs` is refused, as
for any raw image. Decompiling the file beside the database takes them as for that file.
`unlace idb import` with neither `--project` nor `--binary` writes `<db>.unlace` bound to the database,
which `--project` then applies to these commands.

## Everything else

`unlace modes` (list the option presets) also exists, plus minor flags not covered
here (`--no-vars`, `--raw`, `--regions`, `--timeout`, …) — ask the command itself
with `unlace <subcommand> --help`.
