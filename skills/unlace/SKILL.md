---
name: unlace-decompiler
description: Use the unlace CLI to recover searchable C and assembly, trace program logic, and validate findings in CTF solving, vulnerability hunting, malware identification, and program repair. Covers using unlace, not developing the decompiler.
---

# unlace for reversing binaries

unlace provides fast, flexible, source-like decompilation through a CLI on PATH, not an
MCP server. It needs no connection. One-shot commands (`decompile`, `functions`) save no
analysis state between invocations; `project analyze` keeps its results in a project file
beside the binary and reuses them on the next run.
In a checkout, the built CLI is `target/debug/unlace` (`cargo build -p unlace-cli`).

Decompile once for the chosen scope, then reuse the output with `rg`, file reads, and
byte offsets. These examples focus on CTF reversing.

## Choose the scope, then decompile

Default to decompiling the entire binary:

```bash
unlace project analyze ./challenge --language c --jobs auto --option warnlevel caveats
unlace project export ./challenge.unlace --c -o challenge.c
```

`project analyze` stores every function in `./challenge.unlace` (created beside the
binary); a rerun decompiles only what is not stored yet, and `project export --c` writes
the stored C. `--language c` keeps a Rust binary, whose default output is Rust, exportable as C.


`--jobs auto` sizes parallel processing using CPU and memory availability. Use an
explicit count when resources are known, or `--jobs 1` for small workloads where
worker startup outweighs the benefit. A sub-1 MB file is only a rough size guide.

When scale is unknown, `unlace functions ./challenge --summary --json` reports counts,
entry point, reachability, and code bytes. It still loads and analyzes the image, so
skip this extra call if scope is clear. Its `summary.runtime` array names a PyInstaller
or Nuitka bundle, a .NET assembly, a UPX stub, AutoIt, VB6 or twinBASIC with the tool to
use instead; other subcommands print the same hint as a `note:` line on stderr.

For a few dozen short functions, the exported `challenge.c` is manageable to read
directly; `unlace project export ./challenge.unlace --c --function main` prints one.

Select known targets before decompiling: `project analyze` accepts `--functions name1,name2`
or repeatable `--addr 0x401000`. `--filter REGEX` and `--reachable-from main` are only
for `functions` and `project analyze`. Static reachability can miss runtime dispatch.

Use `decompile` for a function needed immediately, a failed function, or an option comparison:

```bash
unlace decompile ./challenge main
unlace decompile ./challenge 0x401230 --addr --json
```

Batch multiple functions instead of looping over `decompile`. Use `project analyze --json`
for structured batch output. When only the code is needed,
`--omit aliases,line_mappings,variables,types` drops those collections (named in the
document's `omitted`), keeping it near the size of the C.

Check per-function errors even after a successful exit. Retry relevant failures
individually; adjust `--max-fn-seconds` for budget overruns.

Keep notes, solver scripts, symbols, addresses, and useful settings outside generated
output. Summarize findings instead of pasting large C or assembly regions.

## Use the embedded documentation

`unlace docs` lists topics and sizes. Read or search only the relevant topic: `cli` for
syntax, supported combinations, exit codes, and JSON schemas; `modes` for presets and
size thresholds; `options` when tuning as below. Use `unlace --help` or
`unlace <subcommand> --help` for quick syntax checks. Avoid loading `unlace docs --all`
or the full option catalog into context for routine analysis.

## Explore options only when the task warrants it

Explore `--option NAME VALUE` only when an error blocks progress or changes the
solution, or the requested operating mode calls for exploration. Skip cosmetic
issues; even a small error matters if it changes the checker's comparison.

1. Identify the concrete discrepancy using assembly, bytes, or observed execution.
2. Search `unlace docs options` by symptom, or `unlace catalog --json` for structured
   discovery. Read `unlace docs phases` only if phase context is needed.
3. Change one relevant option for the affected function, keeping other settings fixed.
   Compare against the original result and evidence; stop once the uncertainty is resolved.

Supply known prototypes/types with `--assert`, or function entries with
`--define-function`; consult `unlace docs cli` for syntax. Save reusable assertions in
an `@file` and check acceptance. `--assert` requires decompilation without a worker
pool (`--jobs 1`).

## Follow challenge clues and verify critical operations

Search the export for input handling, prompts, and success/failure paths. If needed,
query string owners and references:

```bash
unlace strings ./challenge --filter '(?i)password|flag|correct|wrong' --json
unlace crypto ./challenge --json          # AES/SHA/MD5/CRC/TEA/Base64 constants + the functions using them
unlace blobs ./challenge --json           # embedded PNG/JPEG/GIF/BMP/ICO/zip/gzip/xz/zstd files, exact lengths (--extract DIR)
unlace xrefs ./challenge --from main --json
```

For questions that join facts, `unlace sql` runs one read-only SQL statement over the
stored analysis (functions, names, imports, strings, xrefs, the `calls` and `string_refs`
views), built on first use and fast after that; `decompile(func)` pulls the C of only the rows
selected, and the same query runs on an IDA `.i64` (there `decompile()` has no binary and returns
NULL; query the binary for C). `unlace sql ./challenge --schema` lists
the tables, views and functions.

```bash
unlace sql ./challenge "SELECT DISTINCT func, text FROM string_refs WHERE text LIKE '%flag%'"
unlace sql ./challenge "SELECT decompile(caller_ea) FROM calls WHERE callee = 'strcmp' GROUP BY caller_ea"
```

Treat generated C as an estimate. Verify answer-critical branches, widths, signedness,
and indirect calls against assembly or observed execution. End-of-line comments such as
`// no-return` and `// jump-as-call` flag what the C does not show. `--option warnlevel
caveats`, as in the export above, drops the notes on readability rewrites
(`// branch-flip`, `// tail-call`) and the ones a call already states
(`exit(1); // no-return`); leave it out when you need to see where a branch was
flipped or a jump printed as a call. Use `unlace disassemble` for
targeted instructions and `unlace read` for encoded data and lookup-table bytes.
`unlace map ./challenge check --line 12` prints the addresses of the instructions line 12
of `check`'s C came from, and `--addr 0x401020` the text that instruction printed and the
variables live there with their registers and stack slots, so the check starts at the
right instructions.

## Recover from command failures

Read the actual error and apply a relevant suggested correction before retrying.

| Error or input | Next step |
|---|---|
| Packed image (UPX or NEOLite) | Run `unlace unpack ./challenge -o ./challenge.unpacked`, then analyze the output. |
| Entry section not flagged executable | If the bytes are code, retry with `--define-function 0xADDR` using the reported address. Unpack packed images first. |
| Known headerless image | Use `--raw-image` with the correct target, base, and entry, as below. Do not infer these from a damaged header alone. |
| Archive (`.tgz`, `.zip`) | Extract it and analyze the executable inside. |

For a DOS `.COM` loaded at offset `0x100`:

```bash
unlace project analyze ./challenge.com --raw-image \
  --target 'x86:LE:16:Real Mode' --base 0x100 --entry 0x100 --jobs 1
```

Adjust target/base/entry to the image; a bare-metal firmware image usually keeps its
entry in its first word, so `entry = *(uint32_t *)&file[0]` and the base is that value
rounded down to the region start. `--entry` only seeds the load: discovery sweeps the
executable bytes for call targets from there, so an unfiltered `project analyze` stores
what the image calls, not just the seed (`--addr`
to narrow). Raw-image decompilation requires explicit entries and serial execution;
`--summary`, `--reachable-from`, `strings`, `xrefs`, `disassemble`, and `read` require
object metadata.

If corrections fail, record the command and error, then use another decompiler or
dynamic analysis when available. Suggest an issue report after the original task;
if fixing unlace is in scope, consult the [repository](https://github.com/coleleavitt/unlace).

## Share files when delegating

When delegating, give each analyst the binary path, shared project directory, one
bounded question, and relevant symbols or addresses. Request concise findings with
exact symbols, addresses, and evidence; share the running export rather than duplicating it.
