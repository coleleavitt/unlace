# The project file

A project file holds what a person or an agent has worked out about one binary: function entries and
names, prototypes, local names and types, `typedef`s, data declarations, comments, call-site targets,
byte patches, bookmarks, and the rest of the `--assert` vocabulary (`docs/cli.md`, "--assert"). It is
the durable form of an `--assert @file`, in a format scripts can query.

It replaces old unlace's `.unlace`/`.unldb` session file (`crates/unlace-session`, a JSON or
postcard+zstd blob). The kinds of state are the same: renames, comments, type overlays, bookmarks,
patches, variable type overrides, call overrides, and the like. The store is now a SQLite database:
- agents and scripts can read it with plain SQL;
- writes are transactional and safe to run concurrently;
- the whole state is one file.

The code is in `crates/unlace-project` (the store) and `crates/unlace-cli/src/project.rs` (the CLI).

## The file

`<binary>.unlace` by default, beside the binary. It is an ordinary SQLite 3 database:

- `PRAGMA application_id` is `0x554e4c43` ("UNLC"), which marks the file as a project.
- `PRAGMA user_version` is the schema version (5).
- `schema_migrations(version, applied_at)` records each migration.

Opening a file runs any pending migrations, in order, inside one `BEGIN IMMEDIATE` transaction. A file
whose version is newer than the running unlace is refused rather than half-read.

### Binary identity

`binary(id = 1, sha256, path, size)` holds the binary's identity. The SHA-256 of the file's bytes is the
identity; the path and size are only informational. `decompile --project` hashes the binary it was
given and refuses a project made for other bytes. For an `archive:member` or a dyld-cache image, the
hash is of the file on disk. To bind a project to one member, extract it and `init` the extracted file.

### Tables (schema v1; v2 adds `decompile_cache`, v3 `decompiled` and `decompiled_runs`, v4 the analysis tables, v5 `decompile_cache_inventory` and the cache's dependency columns)

`unlace project schema --json` prints every table and column with a one-line description; the
descriptions live in `crates/unlace-project/src/schema.rs` (`DESCRIPTION`), and a unit test keeps them
equal to the real columns.

Each table stores one kind of `--assert` directive, keyed so that a later `set` of the same key
replaces the earlier value.

| table | columns | key | directive it renders |
|---|---|---|---|
| `types` | `name`, `declaration` | the declared name (`struct point`, `point_t`) | `typedef <declaration>` |
| `functions` | `address`, `end_address`, `name` | `address` | `function <address>[-<end>][=<name>]` |
| `data` | `address`, `declaration` | `address` | `data <address> <declaration>` |
| `prototypes` | `function`, `declaration` | `function` (a name or address, as written) | `prototype <function> <declaration>` |
| `patches` | `address`, `bytes` (BLOB) | `address` | `bytes <address> <hex>` |
| `assertions` | `kind`, `target`, `directive` | `kind`, `target` | the stored directive (`param`, `return`, `flow`, `format`, `readonly`, `volatile`, `register`, `noreturn`) |
| `callsites` | `target`, `callee`, `prototype` | `target` (`[<func>::]<callsite>`) | `callee …`, `callproto …` |
| `locals` | `target`, `name`, `type`, `isolate` | `target` (`[<func>::]<symbol>`) | `isolate …`, `type …`, `name …` |
| `comments` | `target`, `text` | `target` (`[<func>::]<addr>`) | `comment <target> <text>` |
| `bookmarks` | `address`, `title`, `description` | `address` | none: a bookmark is for the reader, not the engine |

Addresses are SQLite integers holding the 64-bit address bit for bit. An address above `i64::MAX`,
such as a kernel address, reads as a negative number, so print one with `printf('0x%x', address)`. A
`set` of one column (`name`, `type`, a function's name or extent) keeps the row's other columns.

## How the decompiler uses it

`unlace decompile` and `unlace project analyze` (and `functions`, the whole-binary export and
`decompile-graph`, which share that parser) take the project: `decompile` with `--project FILE`
(else the `<binary>.unlace` beside it, for its cache), `project analyze` with `-o FILE`, which both
applies the project's directives and receives the stored functions. The project's rows are rendered
back into `--assert` directives in the table order above:
1. types first, so later directives can name them;
2. function entries before anything keyed by a function name;
3. a local's `type` before its `name`, so the retype still reaches the original symbol.

These directives go into the run ahead of the command line's own `--assert` flags. A directive given
on the command line for the same thing is applied later, so it wins. The engine path is the one
`--assert @file` takes: each project directive is reported in the run's `assertions` array, and
`--assert-strict` makes a rejected one fatal. `--jobs N` with a project that holds directives is
refused, for the same reason it is refused with `--assert`.

`unlace project set` checks every directive against the engine's grammar before storing it, so a
stored directive always parses. Whether the engine *applies* it is still decided per run, as for
`--assert`. A `bytes <addr> @FILE` is read when it is set and stored as bytes.

## The decompile cache

Schema v2 adds `decompile_cache(key, sha256, tool_version, text, failure, created_at)`. When a project
file already exists (`--project FILE`, or `<binary>.unlace` next to the binary), a text `decompile` of
one function is looked up there before any analysis runs, and stored after a successful run. A warm hit
skips loading and analysis entirely and prints byte-identical output (`/usr/bin/ls main`: 2.44s cold,
0.01s warm).

- The key hashes the full argument vector (minus `--max-fn-seconds` and `--max-fn-memory`), the
  contents of every file an `--assert` reads (an `@FILE`, and a `bytes <addr> @FILE` overlay
  whether given directly or inside an `@FILE`), the command, the binary's SHA-256 and the build
  identity: the release version plus the executable's size and modification time, so any rebuild
  starts fresh. The project's directives are not in the key; a row also has to pass its
  dependency check (below). There is one row per key: a new result replaces the old one.
- A write drops every row from another build.
- Only a run with no failure is stored, so a function that hit `--max-fn-seconds` is decompiled
  again on the next run; that is why the budget flags can stay out of the key.
- A hit replays the output and the exit status only. Notes the analysis prints on stderr (a
  rejected `--assert`, an unstructured goto) appear on the cold run; `--no-cache` shows them again.
- `unlace project schema` lists the table; `unlace project export` leaves it out.
- Requests that change the engine's inputs or output shape bypass the cache: `--json`, `--idb`,
  `--raw`, `--regions`, `--trace`, `--cfg-dot`, `--types`, `--types-cpp`, `--rules`,
  `--language-file`, `--define-function`, `--kassert`, `--decomp-dbg`, `--slice-query`, `--engine`,
  and Rust signature application.
- `--no-cache` on `unlace decompile` neither reads nor writes it.
- The SLEIGH specs ship with the build, so the build identity covers them; while editing a
  `.slaspec` in place, pass `--no-cache`.

### What a cached function depends on

Schema v5 adds `closure`, `inventory` and `digest` to `decompile_cache`, and
`decompile_cache_inventory(digest, entries)`. One `project set` used to throw away every cached
function, because the key hashed every directive. Now a row records what its run read, and a
lookup reuses it only when no directive in that set changed. The rules are in
`crates/unlace-cli/src/decompile/cachedeps.rs`.

A `decompile` of one function is a fresh session over that one target: load, analysis, the
program-scoped directives, then the target's decompile (which also states its tail callees'
prototypes and reads its direct callees' instructions). Its text is therefore a function of the
request, the binary and the directives that reach that session's target. The run records:

- `closure`: the target and every function it reaches by call, tail jump or taken address,
  transitively, over the same reference index `unlace xrefs` uses, plus the targets of `callee`
  directives that bind to a function in it;
- `inventory`: every function entry the session enumerated, with its printed address, extent
  and names. Rows from one session state share an inventory row;
- `digest`: the hash of the project directives relevant under that record, in order.

A directive is relevant to a row when:

| directive | relevant when |
|---|---|
| `typedef`, `data`, `bytes`, `readonly`, `volatile`, `register` | always |
| `name`, `type`, `isolate`, `format`, `comment`, `flow`, `callee`, `callproto`, `split`, `map`, `noprop`, `param`, `return` | unqualified (it binds to whichever function is decompiled), or its `<func>::` names a function in the closure |
| `function <addr>[-<end>][=<name>]` | the entry or extent touches a closure function's extent (its end included), the output prints the address (`sub_4d00`, `DAT_…`, `0x4d00`), the new name or the entry's old name collides with an identifier the output prints (the printer suffixes a local named like a function, `score_1`), or the new name is a closure function's |
| `prototype <func> …`, `noreturn <func>` | `<func>` is in the closure, or the name the declaration gives collides as above |
| anything naming a function by a spelling neither the inventory nor a `function` directive knows, or an unknown kind | always |

Under `--assert-strict`, where any rejected directive fails the run, every directive counts. A
lookup recomputes the digest from the current directives, the stored record and the stored
text. A row stored without a record (none is taken when the call graph cannot be built) is
never reused. Only the directives of a `--project` named on the command line reach the run. A
project that is only beside the binary holds the cache and applies nothing, so editing it keeps
every row.

`unlace decompile … --verify-cache` checks a hit: it decompiles again, prints the fresh text and
exits 1 if the cached text differs. stderr says whether it hit. The tests in
`crates/unlace-cli/tests/decompile_cache_deps.rs` apply a series of edits to `fauxware` and to a
160-function PIE (local rename, function renames, comment, prototype, `noreturn`, `typedef`).
After each edit they verify every selected function this way.

`project analyze` cannot reuse rows like this: one run is one whole-program session (see the
next section), so each function's text depends on what the rest of that session decompiled.

## The decompiled functions table

Schema v3 adds `decompiled(address, options, byte_address, name, aliases, size, text, failure,
tool_version, created_at)`, one row per function and options key, and `decompiled_runs(options,
tool_version, language, seq, stored_at)`, one row per stored run. `unlace project analyze <binary>
[-o FILE]` stores its results there (FILE defaults to `<binary>.unlace` and is created when missing);
with `--json` it also prints the whole-binary document. For a firmware image, container or archive
member, the project is created beside, and bound to, the file named on the command line, not the
image extracted from it. `decompile-all` is no longer a command; `unlace decomp_all` is the same
engine as a one-shot that prints instead of storing. `aliases` is a JSON array. A write drops rows
and runs from another build. Like the cache table, these are not directive tables and are not
exported as JSON.

Each stored run becomes the latest result set, even one that decompiled nothing. A whole-binary run
removes the rows under its key for functions it no longer selects; a narrowed run (`--functions`,
`--addr`, a triage filter) only adds. Assertion outcomes are reported and `--assert-strict` applies
exactly as when nothing is stored.

`unlace project export FILE --c [--function NAME|0xADDR] [-o OUT.c]` writes the latest run as C, in
unsigned address order, in the layout `decomp_all` prints (one formatter,
`unlace_console::project::write_c_function`): a `// Function: NAME @ 0xADDR` header per function (a failed one as
`// Function: NAME @ 0xADDR  (error: ...)`, control characters escaped); `--function` narrows it to
one row of that run, by name, alias or either address, and needs `--c`. The run and its rows are
read from one snapshot. It fails if nothing is stored, and refuses a run rendered in another
language (`--language rust`, or a Rust binary's auto choice): rerun with `--language c`.

A rerun of `project analyze` skips every function this build already stored without a failure under
the same options key, so the second run over a warm file costs a load rather than a decompile
(`/usr/bin/ls`, debug build: 17.7 s cold, 0.57 s warm). A failed function is retried. `--refresh`,
and `--json` (whose document covers every selected function), decompile the selection again. The
key covers the `--option` pairs (output language included), the mode, `--no-vars`, the language
flavour and the contents of its file, the slice, the SLEIGH target, the ARM/Thumb `--isa`, the
raw-image base and its `--entry` seeds (on a raw image `--addr` seeds the load too, so it is
in the key there), the contents
of the rule files, `--define-function`, the assertions the run applied (the project's directives
and the command line's, `@FILE`s expanded) and the binary's SHA-256 -- but NOT which functions were
selected, which is what lets a narrowed run top up the same set of rows.

So after a `project set` of a directive the run applies, the next `project analyze` decompiles
every function again. Keying rows per function, as the decompile cache does, would not reproduce
a full run. The run is one session that passes facts between functions:
- in callee-first order: recovered prototypes and returns (`protoorder`, `voidret`, `narrowret`,
  `callrettype`), callers' votes on callee types (`calleevote`, `narrowargs callers`), and the
  global-array, store-type and callback ledgers (`elemptr`, `storetype`, `callbacktype`);
- in the shared type factory: synthesized structures;
- in the redo budgets: a share of the lines the whole binary printed.

The batch order without `protoorder` still runs the structure, array and store-type sweeps. A
function's text is therefore what that session made of it. Decompiling it again alone, or with
only its neighbours, prints something else, which is why `decompile` does not serve these rows
either. A rename of one local on `/usr/bin/ls` changed only `main` in a full rerun, but only a
full rerun can print that `main`. A bookmark, or a `set` that stores the value already there,
leaves the key unchanged.

`unlace decompile` does NOT read this table. A function decompiled inside a whole-binary run and the
same function decompiled alone are not the same text: the whole-binary run recovers callee
prototypes first, so it names and types more variables (`main` of `/usr/bin/ls` differs on roughly
half its declaration lines). Serving one from the other would make `decompile` answer differently
depending on whether the project file happened to be warm. `project export --c --function NAME` is
the way to read the stored text; `decompile` keeps its own exact-match cache for its own output.

## The analysis tables

Schema v4 adds unlace's own analysis of the binary, in the tables and columns `unlace idb
export-sqlite` writes for an IDA database (idb-rs's `export-sqlite` schema): `meta`, `segments`,
`functions`, `function_chunks`, `names`, `comments`, `imports`, `exports`, `heads`, `strings`,
`xrefs`, and a `pseudocode` view over the latest stored run. One SQL query then reads an IDA export
or unlace's own analysis, and an agent asks "who calls this" or "what uses this string" without
loading the binary again. `docs/cli.md` ("The analysis tables") lists what each holds and gives
example queries; `unlace project schema` describes every column.

- `project analyze` writes them in one transaction, from the program it already loaded for the
  decompile and through the code paths of `unlace functions` (the inventory), `unlace strings` (the
  string inventory, ASCII and UTF-16) and `unlace xrefs` (the reference walk and the data-held
  pointers). Every column only IDA has is NULL; `function_chunks`, `comments` and `heads` are empty.
- `functions` and `comments` already name directive tables, so the analysis ones are stored as
  `analysis_functions` and `analysis_comments`. `project query --analysis` shows them under the
  idb-rs names through temporary views (the directive tables stay reachable as `main.functions`
  and `main.comments`), so a query written for an IDA export runs unchanged.
- `meta` records the run: `analysis_options` (the options key of `decompiled`), `unlace_build`
  and `analyzed_at`. A rerun with the same key by the same build keeps the tables; `--refresh`
  writes them again, and another key or build replaces them. The tables hold one analysis, not one
  per options key: the latest run's.
- They are written by default (release build): 0.01 s on fauxware (21 functions); 0.43 s of an
  80 s whole-binary run on `/usr/bin/ls` (421 functions, 8,167 xrefs), 0.6 MB of its 1.4 MB file;
  42.6 s on a 15 MB stripped x86-64 executable (21,348 functions, 402,631 xrefs, 58,287
  strings), 29.6 MB of file. Nearly all of that is the reference walk, which `unlace xrefs` pays
  on every query (49 s there) and a query on the stored table answers in milliseconds. Against a
  whole-binary decompile it is about 1%; a narrowed run (`--functions`) on a large binary pays it
  once, since a rerun under the same options keeps the tables. `--no-tables` skips them.
- They are not exported as JSON; `project export` covers the directive tables only.

## Reading it

`unlace project query FILE "<SELECT ...>"` runs any statement SQLite reports as read-only and
refuses any other before it runs; the connection is also `query_only` while the query runs. Rows come
back as objects keyed by column name: one document with `--json`, one object per line with `--jsonl`
(also on `get` and `list`), which streams into `jq` or a line-oriented agent. `--analysis` shows the
analysis tables under their idb-rs names (above).

`unlace sql <binary|FILE|db.i64> "<SELECT ...>"` is the query surface built on these tables
(`docs/cli.md`, "unlace sql"). For a binary it opens `--project FILE`, else `<binary>.unlace`
(created when missing, as `project analyze` creates it), else
`$XDG_CACHE_HOME/unlace/projects/<sha256>.unlace` when the binary's directory is not writable,
and writes the analysis tables first when `analysis_current` says they are stale: the same options
key and build check `project analyze` makes, so neither redoes the other's tables. It decompiles
nothing up front. Its `decompile(func)` SQL function is `unlace decompile <binary> <func>
--project FILE`, through the decompile cache above, so the text is the single-function text and
a repeated query is a cache hit. It shows `analysis_functions` and `analysis_comments` as
`functions` and `comments` without a flag, and the read-only connection is opened with SQLite's
read-only flag as well as `query_only`.

## Concurrent writers

The database runs in WAL mode with a 5-second busy timeout, and every write (one `set`, `unset`,
`import`, a decompile cache store or a `project analyze` store) is a single `BEGIN IMMEDIATE`
transaction. Writers take turns. A writer that waits longer
than the timeout fails with "database is locked" and changes nothing. Readers, including a
`decompile --project` that is running, see a consistent snapshot and never block a writer. Two writers
setting the same key: the later commit wins. A `set` of several directives is all or nothing.

## From an IDA database

`unlace idb import <db.i64|db.idb> [--project FILE | --binary BIN]` fills a project from an IDA
database: its local types, functions (entries, extents, names), prototypes and comments, as the
`typedef`, `function`, `prototype` and `comment` rows above. The database records the hash of the
file IDA loaded; importing into a project bound to other bytes is refused unless `--force`. See
`docs/cli.md`, "unlace idb".

## Review in git

`unlace project export FILE` writes the whole state as canonical JSON. Every list is sorted by its key,
addresses are `0x` hex strings, patches are hex, and the output ends with a newline, so the same state
always gives the same bytes and a diff shows only what changed. `unlace project import FILE JSON`
writes it back in one transaction. Rows merge, and the imported value wins per key; with `--replace`,
the tables are emptied first. An export made from another binary is refused.
