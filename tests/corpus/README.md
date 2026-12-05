# -O2 measurement corpus

Small, self-contained C programs with known behaviour, built the way real
software ships (`-O2`, stripped and unstripped) so that decompiler changes can
be measured on optimized code. The 15 golden fixtures cannot show `-O2`
problems; this corpus can. See `docs/architecture/pipeline-redesign-2026-10.md`
("Measurement").

Three checks read it (the first two on main; `cargo xtask corpus`, which the archived master had, is gone):

```bash
# 1. recompile-and-run with the semantic suite's resolver, gated per row (tools/semantic/run.py --corpus)
python3 tools/semantic/run.py --unlace target/release/unlace --sleighpath specs --corpus \
    --config x86_64-gcc,x86_64-clang --jobs "$(nproc)" --details \
    --baseline tests/corpus/outcomes.toml --metrics-json out/corpus-metrics.json
# 2. the text counters of every function, gated against tests/corpus/metrics.toml
python3 -m scripts.quality.corpusgate check out/corpus-metrics.json
python3 -m scripts.quality.corpusgate compare off.json on.json     # per-function delta of an option A/B
# 3. DWARF-scored metrics and an A/B per option (scripts/quality, "Quality harness" below)
```

The first two build every program at -O2 (the x86_64 configurations of tools/semantic: `-fno-pie
-fno-stack-protector -fcf-protection=none`, `-no-pie`), strip the build, decompile the stripped twin,
and swap each function of the program's own sources, one at a time, for its decompiled C in an -O0
build of the same sources (`-ffunction-sections`, the measured symbol weakened, the decompiled
`sub_<addr>` names renamed to the symbols they stand for, by-address data resolved against the -O2
image as tools/semantic does). The relinked program must reproduce the original build's exit status
and stdout. A function that is, or calls, a compiler clone (`f.part.0`) is reported untestable.
`--programs a,b` runs some programs; `--option NAME VALUE` runs with an option (run both arms with
`--metrics-json` and `corpusgate compare` them). `outcomes.toml` pins every row and the run fails
only when a row that passes there stops passing; `metrics.toml` pins the text counters, and
`corpusgate check` fails when a counter of a function rose, a function vanished, or a config's printed
lines per source line rose by more than 2%. Re-pin only in a commit that says why. Limit of the relink check: read-only data is linked as a copy of the
original section's bytes, so a table of pointers into the -O2 build's strings keeps stale addresses;
`calendar.weekday_name` and `tokenizer.kind_name` read `wrong` for that reason, not because of the decompiled C. Not run: the PIE and
hardened (`-fstack-protector-strong`, `-fcf-protection=full`) builds and the aarch64 freestanding build
of the archived master's matrix (`rt/`, `include/freestanding/` are its inputs; no runner for them).
`baseline.toml` and `BASELINE.md` are the archived master's last measurement of that matrix, kept as the
record; nothing on main reads them.

## Metrics

Measured per source function (the functions whose DWARF declaration lies in
the program's sources, located by address in both builds). Lower is better
except recompile passes.

- flag vars: variables carrying a condition flag (declared `// ZF` etc.,
  assigned from `__OFSUB__`-style idioms, or packed into an NZCV word).
- gotos, empty blocks (`{}` bodies).
- dead stores: assignments to a local or parameter that is never read.
- leaked temps (`// temp` declarations), register carriers (`// rax`,
  `// reg?` declarations).
- raw stack: `*(T *)(...)` dereferences off `rsp`/`rbp`/`sp`/`x29` or a
  variable standing for one.
- arity mismatch: printed parameter count differs from the DWARF prototype
  (compiler clones such as `f.part.0` are excluded).
- lines/src: printed non-comment lines per source line.
- missing: source functions with no printed function at their address.
- recompile: the decompiled function, compiled from unlace's listing, replaces
  the function in an `-O0` build of the program's own sources (its symbol is
  weakened there); the relinked program must reproduce the original exit
  status and stdout. AArch64 programs run under `qemu-aarch64`. Functions that
  are, or call, compiler clones are untestable this way.

The metrics read the printed C only, so they stay valid while the pipeline
behind the printer changes.

## External corpus

`cargo xtask corpus` also decompiles the binaries listed in
`/home/cole/SiteResearch/ida-rs-corpus/manifest.json` when that directory
exists (`--external DIR` to point elsewhere, `--no-external` to skip). Those
have no sources, so only output metrics are reported, and they are not part of
the baseline. Binaries over 4 MiB, and binaries shipped with IDA Pro, are
skipped.

## Adding a program

1. Add `src/<name>.c` (or vendor sources under `third_party/` with their license
   and upstream commit). Programs must be deterministic, read no input, print
   their results with `printf`, and define every function at column 0 with a global symbol (the
   source-text counters of `scripts/quality/srcmetrics.py` read it that way).
2. Add a `[[program]]` entry to `corpus.toml` and one to `scripts/quality/corpus.toml`.
3. Run the first two commands above with `--save-baseline tests/corpus/outcomes.toml` and
   `corpusgate pin out/corpus-metrics.json`, and commit both files with the program.

## Licensing

- `src/*.c`, `rt/`, `include/` and `corpus.toml` are original to unlace and carry the repository license (`LICENSE`).
- `third_party/crypto-algorithms/` is public domain (Brad Conte); see `third_party/crypto-algorithms/VENDORED.md` for upstream commit and the copied README.

## Quality harness

The 25 programs in `corpus.toml` are also listed in `scripts/quality/corpus.toml` (sources point
into this directory), so `python3 -m scripts.quality build` and `score` measure them with DWARF ground
truth, as the synthetic and package units already are. That path reports metrics and a `-fsyntax-only`
recompile check. The relink-and-run check is `python3 -m scripts.quality.relink --unit <name>`: it
builds each program at -O0 with its defined functions weakened, relinks each function as decompiled
from the -O2 image, and compares exit status and stdout. `tools/semantic/run.py --corpus` (above) is the same
relink-and-run with by-address names resolved, from the stripped -O2 build, and it is the gated one.
