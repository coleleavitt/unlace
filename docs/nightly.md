# The nightly run

`.github/workflows/nightly.yml` runs once a night on `main` (07:17 UTC, after the
release) and answers one question about the day's merges: **does the semantic suite still
pass?** The `semantic` job builds unlace, decompiles every function of the `tools/semantic`
construct cases, compiles the emitted C in place of the original and runs it, for
`x86_64-gcc`, `x86_64-clang` and `aarch64-zig` at `-O0` and `-O2`. The per-push gates and
the workspace suite are not repeated: every push to `main` already ran them
(`notes/test-tiers.md`).

## How a change is judged

`tools/semantic/run.py --baseline tools/semantic/baseline.toml` fails the job when a row
that passes in the baseline no longer passes, and when a case cannot be set up at all (its
original fails to compile or link). Rows that newly pass are listed in the report so the
baseline can be raised. The table is the job's summary on the run page; the
per-row data is the run's `semantic-nightly` artifact (30-day retention). How the suite
works and how to re-record the baseline: `tools/semantic/README.md`.

## Running it locally

```bash
cargo build --release -p unlace-cli
mkdir -p out
python3 tools/semantic/run.py --unlace target/release/unlace --sleighpath specs \
    --config x86_64-gcc,x86_64-clang,aarch64-zig --opt O0,O2 --jobs "$(nproc)" \
    --baseline tools/semantic/baseline.toml --json out/semantic.json --markdown out/semantic.md
```

The aarch64 rows need zig 0.15.2 (the release the baseline was recorded with) and
`qemu-aarch64`; the x86_64 rows need gcc and clang.
