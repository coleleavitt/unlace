# The oracle: unlace against DWARF and Hex-Rays

The oracle answers two questions on one corpus:

1. **Did this change make unlace worse?** The merge gate. The base build and this build
   decompile the same binaries, every function is scored against its DWARF ground truth,
   and `scripts.oracle diff` fails when a function loses a correctness metric or a quality
   mean moves past its tolerance.
2. **Where is unlace worse than IDA?** Hex-Rays (through idalib) decompiles the same
   binaries, is scored on the same metrics, and both sit in one SQLite file you query.

It replaces the Ghidra string assertions as the measure of output: those pin Ghidra's
spelling and fail when unlace prints something better. The datatest and stage corpora still
run on every PR, but as a smoke test (every file loads and runs; nothing checks the text).

Code: `scripts/oracle/` on top of `scripts/quality/` (corpus, ground truth, metrics,
results store; see `docs/quality-harness.md`). Thresholds: `tests/oracle/thresholds.toml`.
The last committed comparison with IDA: `tests/oracle/summary.toml`.

## Running it

```bash
# the corpus: the synthetic programs, x86_64, gcc and clang at O0/O2/Os (~1,300 functions, ~10 s)
python3 -m scripts.quality build --no-packages --arch x86_64 --out /tmp/corpus

# Hex-Rays every binary (needs idalib: `python3 -c 'import idapro'`; ~40 s)
python3 -m scripts.oracle ida --corpus /tmp/corpus/corpus.json --out /tmp/ida

# score an unlace build (and the IDA output) into ~/.cache/unlace-quality/oracle/oracle.sqlite
python3 -m scripts.oracle run --corpus /tmp/corpus/corpus.json --ida /tmp/ida --label main \
  --unlace target/release/unlace

# the gate: two labelled runs of unlace, head against base
python3 -m scripts.oracle run --corpus /tmp/corpus/corpus.json --no-ida --label mine \
  --unlace ../my-worktree/target/release/unlace
python3 -m scripts.oracle diff main mine        # exit 1 on a regression

# unlace vs IDA; --write-summary refreshes tests/oracle/summary.toml
python3 -m scripts.oracle report --run main --write-summary
```

`ORACLE_IDA_PYTHON` names the Python that has `idapro` when it is not the one running the
oracle. IDA runs one process per binary (idalib holds one database per process), writes
the `.i64` beside a copy of the binary, and `unlace idb export-sqlite` turns that database
into `ida.sqlite` next to it, so IDA's function boundaries, prototypes and xrefs are
queryable too.

## The database

The `scripts.quality` schema (`runs`, `binaries`, `functions`, `results`, `metrics`, the
`scores` view) plus three views:

- `latest_runs`: the newest run of each tool;
- `vs_ida`: one row per (function, metric) with the latest unlace and IDA values;
- `unlace_worse_than_ida`: the rows of `vs_ida` where unlace is on the wrong side.

```sql
SELECT metric, count(*) FROM unlace_worse_than_ida GROUP BY metric ORDER BY 2 DESC;
SELECT binary, function, unlace, ida FROM unlace_worse_than_ida WHERE metric = 'gotos' LIMIT 20;
```

Some metrics read fields only unlace's JSON has (its variable list, warnings, line maps) or
its own spellings (`undefined8`); IDA's value there means nothing, so `report` marks them
`comparable: false` and leaves them out of the summary (`UNLACE_ONLY` in
`scripts/oracle/oracle.py`).

## The gate

`tests/oracle/thresholds.toml` has two lists:

- `[correctness]`: a function that had the metric (found, decompiled, recompiles, an exact
  prototype, ...) and loses it is a regression; more than `max_regressions` fails.
- `[quality]`: the corpus mean may not move the wrong way by more than `tolerance_pct`.

unlace's output is deterministic, so an unchanged build diffs to zero. A change that trades
one metric for another shows up as a gain and a loss in the same table; raise a tolerance
only in the PR that needs it, and say why.

## In CI

The `oracle` job in `.github/workflows/tests.yml` builds the base (the merge base of a PR,
the parent of a push) and this commit, builds the corpus, scores both and runs the gate. It
needs no IDA, so it runs on every PR, forks included.

On pushes to `main` and manual runs, with the IDA secrets set, the job also clones the IDA install
from the private `coleleavitt/ida-ci-assets` repository (`ida-9.5-local/`: the local install packed
with tar+zstd in 90 MB parts, sha256 pinned in the workflow) with a read-only deploy key,
writes the licence and `ida.reg` from secrets, decompiles the corpus with Hex-Rays and
appends the unlace-vs-IDA table to the job summary. It never runs on a pull request: a PR's
workflow and scripts are the PR author's code, and that code could read the secrets. IDA is
never cached or uploaded and is deleted at the end of the job; only the gate's JSON is kept as
an artifact.

Each run is scored with its own checkout's SLEIGH specs (the base with the base worktree's), so
a spec change shows up in the comparison. A corpus cell that fails to build fails the job,
since it would drop its functions from both runs.

| Secret | Holds |
|---|---|
| `IDA_ASSETS_SSH_KEY` | the private half of `coleleavitt/ida-ci-assets`'s read-only deploy key |
| `IDA_LICENSE` | `~/.idapro/idapro.hexlic` |
| `IDA_REG` | `~/.idapro/ida.reg`, base64 (it records the accepted licence terms batch mode needs) |

To refresh the IDA install: pack `~/.local/share/ida/9.5` with
`tar -I 'zstd -T0 -10' -cf ida-9.5-local.tar.zst 9.5`, replace `ida-9.5-local/part-*` in
`coleleavitt/ida-ci-assets` with `split -b 90M -d -a 2 ida-9.5-local.tar.zst part-`, update
`ida-9.5-local/SHA256`, and update `IDA_ASSET_SHA256` in the workflow.
