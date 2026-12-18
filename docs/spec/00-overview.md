# 00 — Overview & machinery

```yaml
Anchors:
  - crates/unlace-middle/src/substrate
  - crates/unlace-decomp/src/p0_knowledge
  - crates/unlace-middle/src/p0_knowledge
  - crates/unlace-decomp/src/infra
  - crates/unlace-middle/src/infra
  - crates/unlace-middle/src/engine
  - crates/unlace-middle/src/spec
  - crates/unlace-cli/src
  - crates/unlace-console/src
  - crates/unlace-ghidra/src
```

This chapter is the machinery every other chapter assumes: the two tiers and their
hand-off, the front-ends, the IR containers, the knowledge plane, the two
`Architecture` types, the pass scheduler, and the feedback edges that make the
pipeline non-linear. The algorithms themselves live in chapters 01–09; this is how
they are hosted, ordered, configured, and restarted.

Overlapping DWARF stack locals are views of shared bytes. Before seeding local
symbols, `unlace_dwarfstack` groups connected overlapping intervals into one union
with an exact byte extent. Locals of one type at one offset (a compiler reusing
a frame slot for identically typed variables) are a single view, so such a group
stays one ordinary local under the first debug name. Each remaining view is a
union member named after its debug local, with a numeric suffix when names
repeat or collide with the raw `storage_bytes` member. Interior views use padded
structures at the recorded offsets; generated layout attributes preserve
nonnatural alignment. Adjacent objects remain separate. Synthetic types are reused only when their complete
layouts match, and explicit console mappings take precedence over intersecting
debug recommendations. Debug locals have no lifetime ranges here, so overlapping
names never justify independent C objects. If a conflicting extent cannot be
represented, its optional locks are omitted while the original debug facts remain
available and ordinary machine storage recovery proceeds. Use `stackviews on`
when overlapping views escape through calls so frame stores and subsequent reads
retain their shared storage identity.

C declarations supplied through the console or strict CLI assertions retain a
`volatile` qualifier on the type layer where it was written. `const` and
`restrict` are accepted and dropped, so they leave emitted C unchanged; the type
layer can carry them, but no declaration attaches them. Specifier qualifiers attach to the base before declarator
modifiers are applied; qualifiers following `*` attach to that pointer, including
in parameters and return types. A qualified type retains its underlying shape
for existing type consumers and an interned link to its unqualified type for
identity and spelling. Typedefs retain their own names and inherit the underlying
qualification. Unlace's type encoder preserves anonymous qualified layers in a
`qualified` element with a qualifier bit mask and an underlying type reference;
unqualified types keep their existing encoding.

The object-file bootstrap records an explicit ARM/Thumb input selection in
`Architecture::input_arm_isa_override`. This is an input fact, separate from
analysis options: metadata painters preserve it when discovery or graph/xref
commands revisit the code. Context precedence and decoder selection are
described in chapter 01, §1.3.

## 0.1 The two tiers

unlace is two engines with one boundary. The **program-preparation tier**
(`unlace-analysis`, chapter 01) looks at the whole binary once — loader parse, symbol
and relocation markup, strings, DWARF, entry discovery, the Listing, the no-return
family — and produces *facts*. The **decompiler tier** (`unlace-decomp`, chapters
02–09) analyzes one function at a time and never scans the program; everything it
knows about the outside world it reads from the knowledge plane (§0.4) that the
first tier populated. The analysis tier, symmetrically, never touches the
per-function IR.

The Listing keeps instruction records in bounded 1,024-row chunks and groups
their private address-index rows into 4 KiB pages. Exact lookups binary-search
within a page; range queries visit only intersecting pages and trim their boundary
rows. The index key remains independent of mutable instruction addresses, and
cloned Listings retain independent records.

(unlace) The hand-off is a three-step *stash → flags → gated commit* protocol, and
the order is load-bearing:

1. **Stash at load.** `crates/unlace-console/src/engine.rs
   (bootstrap_from_object)` opens the object, builds the engine, then runs every
   analysis pass read-only over the parsed image
   (`crates/unlace-analysis/src/passes.rs (run_default_analyses_per_pass)`).
   Nothing is committed: the per-pass facts — function/data symbols, discovered
   entries, no-return marks, no-fall-through call sites
   (`crates/unlace-analysis/src/pass.rs (AnalysisOutput)`) — are parked on
   the program keyed by pass id (`crates/unlace-console/src/engine.rs
   (ConsoleProgram::pending_analysis)`).
2. **Flags.** The caller applies its `option` lines. Each analysis pass has an
   enable flag on the engine `Architecture` (`crates/unlace-middle/src/infra/architecture.rs
   (reset_defaults_internal)`, the `analysis_*` block), flippable per run.
3. **Gated commit at the read-symbols boundary.**
   `crates/unlace-console/src/ifacedecomp.rs (IfcReadSymbols)` calls
   `crates/unlace-console/src/engine.rs (ConsoleProgram::commit_pending_analysis)`,
   which drains the stash, drops the facts of any disabled pass
   (`crates/unlace-console/src/engine.rs (analysis_pass_enabled)` — an
   unregistered id fails *open*, so a new pass runs by default unless it is
   output-changing and registers a default-off gate), merges the survivors in pass
   order, and installs them through
   `crates/unlace-console/src/engine.rs (commit_analysis_output)`. Every
   commit arm is additive and idempotent against the loader symbols already
   installed *in the symbol table*: the discovered-entry arm's overlap check
   resolves **across scopes**
   (`crates/unlace-middle/src/p0_knowledge/database.rs
   (Database::find_function_across_scopes)`, the port of C++ `Scope::queryFunction`,
   which spans the scope tree; it visits only the scopes that mapped a function at
   the address, since a demangled C++ image has a scope per class), so a function already known under a *namespaced*
   name is recognized as present and no placeholder is installed over it. Scoping
   that check to the global scope alone was the DIV-59 defect: a demangled C++
   funcsym lives in its namespace scope (`std::terminate` is base `terminate` in
   scope `std`), the synthetic `sub_<addr>` the arm would name a rediscovered entry
   carries no `::` and therefore resolves to GLOBAL, so the probe missed the real
   symbol and installed a duplicate beside it — and since the cross-scope resolver
   searches global first, that duplicate then shadowed the real name for
   `FlowInfo::queryCall`, rendering `sub_<addr>` at every C++ call site on any
   surface that enables a discovery pass. Idempotence does **not** extend to the
   flat name→address stream
   `crates/unlace-console/src/engine.rs (ConsoleProgram::register_symbol)`
   maintains: that retains by NAME, so an entry the loader already named
   accumulates a second record whenever a pass supplies a different name for it —
   a debug-info name (DWARF/PDB/pclntab/objc), a FID rename, or the generated
   `sub_<addr>` placeholder for a rediscovered entry. Several names for one entry
   is therefore the normal state, and §0.2 defines how the whole-binary surfaces
   collapse it.

   That stream (`crates/unlace-console/src/engine.rs (SymbolStream)`) is
   an insertion-ordered record list plus a name index, not a bare vector.
   Retaining by name as a rescan costs a full pass with a string compare per live
   record on every registration, and the analysis tier registers one symbol per
   discovered function, so the load is quadratic in the number of functions — and
   the generated `sub_<hex>` names all share a length and a prefix, so the length
   pre-filter never fires and a real byte compare runs at every visit. Registering
   a name instead tombstones that name's indexed records and appends the new one;
   iteration skips the tombstones and reports exactly the sequence a
   retain-and-append would, so the indexing is invisible to every consumer above.

Two pass families cannot run at load at all and are deferred *into* the commit:
the Listing walk and its consumers (the call-graph no-return fixpoint, §1.6–§1.7;
`crates/unlace-analysis/src/passes.rs (run_listing_consumers)`) and the
scalar-operand markup (`crates/unlace-analysis/src/passes.rs
(run_operand_refs)`). Both decode through the engine's SLEIGH translator, whose
program load-image is only attached after the load-time pass list runs — so
`commit_pending_analysis` re-parses the stashed image bytes and runs them at the
boundary, when their gates are finally known.

The failure mode of this protocol is silent: an analysis option applied *after*
the read-symbols boundary is a no-op — the facts were already committed or
dropped, and the drained stash means a second `read symbols` re-commits nothing.
Every driver therefore emits option lines strictly between `load file` and
`read symbols` (`crates/unlace-cli/src/decompile_all.rs (load_program)`,
`crates/unlace-cli/src/decompile/script.rs (build_script_for_input)`).

The commit is also not transactional. Its arms mutate the architecture in place
and in order, so an arm that fails leaves the earlier ones applied and abandons
every later one — library and DWARF prototypes, processor-context paints,
tracked register values, call-fixups, stack locals, source-line comments — and
the drained stash makes it unretryable. A partial commit is therefore a *failed*
load, not a degraded one, and every surface says so and stops: the in-process
drivers propagate the error as `read symbols (analysis commit) failed: <reason>`,
and the subprocess driver recovers the same reason from the console transcript
and reports it identically (§0.2). Nothing about a partially-committed program is
visible in the C it would render, which is what makes reporting it — rather than
printing that C — the contract.

**Parity isolation.** The XML `<binaryimage>` bootstrap the datatests use
(`crates/unlace-console/src/engine.rs (bootstrap_program)`) never runs
the analysis tier: nothing is stashed, so the gated commit is structurally a
no-op and the datatest parity oracle (`docs/baseline.json`) cannot be perturbed
by any analysis change. Only the real-object path pays for — or benefits from —
tier one.

## 0.2 Front-ends and the whole-binary walk

The public command names and handlers have one ordered table in
`crates/unlace-cli/src/main.rs`. Dispatch and the top-level help's
command list use that same table. Help integration tests discover the names
from the real CLI, reject empty or repeated entries, and exercise both help
spellings for every advertised command. Version/help aliases remain separate;
missing or unknown commands retain exit status 2 and diagnostics on stderr.

The CLI shares flag-value and option-pair consumption in
`crates/unlace-cli/src/args.rs`. Command-specific parsers retain their
flag sets and diagnostics; option names are validated before loading, and pairs
remain in argv order when forwarded from `decompile --json` to `decomp_all`.
Missing flag values make the parsers return a usage error (exit status 2)
immediately, without invoking the command engine.

String filtering is separate from inventory and reference attribution. The
private `crates/unlace-cli/src/strings/filter.rs (Regex)` module owns
the existing pattern grammar, case folding and bounded matching. A repetition
carries its node, limits and greedy/lazy policy together; ordinary and counted
quantifiers share suffix handling. Count parsing scans all ASCII digits before
checking the value, so overflow retains the same cursor and literal-brace
fallback behavior. Match-budget accounting and warnings remain unchanged.

The private `crates/unlace-cli/src/decompile_all/callee_first.rs`
owns callee-first execution for whole-binary and project-export commands.
It applies the call-graph plan, runs caller-vote rounds and structure convergence,
parks eligible callbacks, then converges element globals. Results retain target
order. Each planned decompile copies the driver's output options and changes
only prototype parking; ledger resets, budgets and failed-redo handling remain
part of the same execution path. Loading and target selection stay in the parent
command module, while call-graph planning stays in `callgraph.rs`.

FID library ingestion deduplicates across inputs in
`crates/unlace-cli/src/fid.rs (dedup_records)`. Membership is keyed by
full hash, specific hash and borrowed name; a retain mask preserves input order
and the first record's metadata without cloning names. Different names or
specific hashes remain separate records. Database serialization and command
diagnostics are unchanged.

The database serializer visits full-hash buckets in ascending hash order and
retains insertion order within each bucket. Names are interned on first
encounter through one entry lookup, and repeated names reuse the same byte
offset. Both hash maps are private lookup indices; the serialization traversal
sets record and string-blob order explicitly. The flat format, version and
reader behavior are unchanged.

Archive-member loading is owned by
`crates/unlace-cli/src/fid/archive.rs`. Each object member is written to
a privately created temporary file whose guard removes it after loading or on
unwind. The writing handle is closed before the path-based loader opens it;
simultaneous ingests have independent member files. Non-object members are
still skipped, bootstrap failures retain the archive/member warning, and
record order and cross-input deduplication remain unchanged.

Archive inputs to the image commands are settled before dispatch by
`crates/unlace-cli/src/armember.rs (resolve)`. An argument that names
an `ar` archive, alone or as `lib.a:NAME`, is replaced by the path of one
member: the one `--member NAME` or the `:NAME` suffix names, else the only
object member, else the only object member defining a symbol that another
argument spells (a Mach-O name also matches without its leading underscore).
Any other case is a usage error listing the object members. A name stored
more than once is selected as `NAME#K`, its K-th occurrence, and an argument
that is an existing file is never split at a `:`. The member is written under
an owned temporary directory that is removed when the command returns; a thin
archive's member is named in place, resolved against the archive's directory,
and must be a regular file (read on demand, one at a time), with a `note:`
when its path leaves that directory. `--member` with no name prints the member
list, and `functions` with no member re-runs itself once per object member
(`--member=NAME`) and joins the listings with a `member:` prefix on each name.
Commands never see the archive, so a member loads exactly as its `.o` does.

The same resolution covers a tar archive (plain or gzip-compressed), a zip
archive and a U-Boot FIT image, whose member tables come from
`crates/unlace-analysis/src/loader/firmware/bundles.rs (Bundle::parse)`
(chapter [01](01-program-prep.md)). A member is named by
its stored path or its FIT `/images` node name and is decoded only when it is
selected or tested for being an object. A FIT with no member named selects the
image its default configuration boots, else its only object member, else its
only image with a load address (`crates/unlace-cli/src/armember.rs (select)`).
A selected FIT image that states a load address and is not an object file is
not staged by this module for `decompile`, the batch engine (`decomp_all`,
`project analyze`; `decompile-all` is only its internal label), `functions` and
`map` (`rawfront.rs (RAW_COMMANDS)`) when the FIT is the first argument:
`resolve` returns its flat image (`Resolved::Flat`) and
`crates/unlace-cli/src/rawfront.rs (prepare)` lays it out as it does a U-Boot
legacy image. Every other command (`disassemble`, `xrefs`, `decompile-graph`,
...) stages the member as a file, like an archive member. A tar or zip archive with no
object member and no member named is passed through untouched, so the loader
reports it as it did before these formats were recognized.

Text decompilation owns its C and optional region-output files for the entire
console run, including a discovery retry. Each file is privately created and
its initial writing handle is closed before launching the console. Scope exit
removes both files on success, error or unwind; file-creation failures return
a driver error before spawning the console. Script ordering, empty-output
handling and recovered pipeline diagnostics remain unchanged.

Inventory queries share function attribution and address records through
`crates/unlace-cli/src/function_info.rs`. Attribution prefers the
reference walk, then the engine's inventory. String and constant rows prefer
their canonical inventory names before entry, symbol and generated-name
fallbacks. Cross-reference queries retain their separate target/global-name
precedence but share the generated-name fallback and ordered function JSON
record. No query command depends on another command's implementation.

Browser smoke tests use `integrations/web/test/cdp-client.mjs` as a checked
process boundary: spawn, exit and port-deadline failures retain bounded stderr
diagnostics and clean up the owned profile. Availability skips remain the
caller's decision; a failed launch is not converted into a skip.

Four front-ends drive one engine assembly:

- **The console** — `decomp_dbg`
  (`crates/unlace-console/src/bin/decomp_dbg.rs`), the interactive
  command interpreter (`load file` / `read symbols` / `decompile` / `print C`),
  and the datatest harness `decomp_test_dbg`
  (`crates/unlace-harness/src/bin/decomp_test_dbg.rs`), which drives the
  same bootstrap over the XML corpus. This is the parity surface: it never arms
  the watchdog and (on the XML path) never runs tier one.
- (unlace) **`unlace decompile`** (`crates/unlace-cli/src/decompile/script.rs
  (build_script_for_input)`) — subprocess-per-function: it scripts a fresh `decomp_dbg` for
  each request, so every invocation re-parses the SLEIGH spec and re-runs the
  whole-binary analysis. It injects `option listing on` by default (unless the
  caller names `listing`), so the no-return analyses fire even on the
  single-function path. Its two selection forms resolve the printed function name
  the same way: `load function <name>` carries the requested name through, and
  `--addr <vma>` (`crates/unlace-console/src/ifacedecomp.rs
  (IfcAddrrangeLoad)`) first asks the symbol table what is installed at that
  address — across scopes, so a demangled C++ entry reports its qualified
  `Class::method` form — and only falls back to the generic
  `Architecture::name_function` (`sub_<addr>`) for a genuinely unknown address. An
  explicit `load addr <vma> <name>` still wins over both. Before DIV-59 the address
  form skipped the lookup entirely, so an addressed function on an **unstripped**
  binary printed a `sub_<addr>` header that the by-name form printed correctly.
  Because the engine runs in another process, this surface holds no error object:
  it recovers what failed from the transcript
  (`crates/unlace-cli/src/decompile.rs (check_errors)`), and does so to
  the same wording the in-process surfaces produce, so one failure reads the same
  from all four commands (DIV-90). A failed `load file` prints the escaped error
  and then `Could not create architecture`, so the reason is the line before the
  trigger; the generic `(unsupported/!recognized binary)` wording is only the
  fallback for a transcript that carried no reason at all. A failed analysis
  commit is an `Execution error:` the console prints while **keeping the session
  alive**, so `print C` still renders C and the command's exit code is the only
  thing left to distinguish a program whose debug facts were dropped from a
  binary that never had any: each console diagnostic is attributed to the command
  echo above it, and one belonging to `read symbols` is reported with the
  in-process surfaces' message and exit code rather than the C. A refused
  `option` line is read the same way and reported ahead of it (`option_failure`,
  below). When a project file is in effect (`--project FILE`, or `<binary>.unlace`
  beside the binary), a text request with none of the flags that change the engine's
  inputs or output shape runs in process instead, through the project's decompile cache:
  the key hashes the arguments, the contents of every file an `--assert` reads, the
  binary's SHA-256 and the build identity, and only a run with no failure is stored. A row
  also records what its session read (the target's call-graph closure and the function
  inventory) and the digest of the `--project` directives relevant under that record. A
  lookup reuses it only while that digest is unchanged, so an edit the function cannot
  depend on keeps it (`crates/unlace-cli/src/decompile.rs (run_in_process,
  SingleRequest::cache_key)`, `crates/unlace-cli/src/decompile/cachedeps.rs`;
  `docs/project.md`, "What a cached function depends on"). `--no-cache` bypasses it;
  `--verify-cache` decompiles again on a hit and fails if the two differ.
- (unlace) **`unlace sql`** (`crates/unlace-cli/src/sql.rs (query, prepare_connection)`) —
  one read-only SQLite statement over the idb-rs tables of a binary's project, a project
  file or an IDA database's export. Its tables are built or reused as needed
  (`crates/unlace-cli/src/sql/source.rs (open)`): a binary's analysis tables are written
  without decompiling when the options key or build changed
  (`crates/unlace-cli/src/decompile_all.rs (ensure_analysis_tables)`), and an `.i64` is exported
  into the user cache under its SHA-256. The connection is read-only, a statement that could
  write is refused, a row limit and an interrupt timer bound it. The views
  (`crates/unlace-cli/src/sql/views.rs (VIEWS)`) and SQL functions
  (`crates/unlace-cli/src/sql/functions.rs (FUNCTIONS)`) are each one table, the registration
  point for later analyses; `decompile()` is the single-function decompile through its cache
  (`crates/unlace-cli/src/decompile.rs (decompile_text)`).
- (unlace) **`unlace project analyze` / `unlace decomp_all` / `unlace functions`**
  (`crates/unlace-cli/src/decompile_all.rs (run, decompile_all)`) — the
  whole-binary, machine-readable surface. `project analyze` is the public entry:
  it stores each function in the project file's `decompiled` table and records
  the run in `decompiled_runs` (a whole-binary run replaces its result set, a
  narrowed one tops it up; `docs/project.md`), and `project export --c` reads the
  latest run back (`crates/unlace-project/src/lib.rs (Project::functions_put,
  Project::functions_latest)`). Before the decompile loop it also stores the loaded
  program's analysis (inventory, names, sections, imports, exports, strings, the
  reference walk) in the idb-rs `export-sqlite` tables, unless the stored analysis
  is from the same options key and build
  (`crates/unlace-cli/src/decompile_all.rs (store_analysis)`,
  `crates/unlace-cli/src/project/tables.rs (collect)`,
  `crates/unlace-project/src/analysis.rs (Project::analysis_put)`). `decomp_all` is the hidden one-shot entry the `--jobs` workers,
  tests and scripts use. The engine behind both: load and analyze **once** in-process
  (`bootstrap_from_object` → options → `commit_pending_analysis`, i.e. the
  `load file` + `read symbols` seam inlined,
  `crates/unlace-cli/src/decompile_all.rs (load_program)`), then loop
  `decompile_func_full_with_override_dyn` + `print_c` over every selected
  function. A failed function degrades to a per-function `error` record — the
  pipeline drive catches un-ported-seam panics, and the render/variable
  extraction is wrapped in its own `catch_unwind` so a printer invariant cannot
  discard the functions already decompiled. `unlace functions` is enumeration
  only, but it enumerates what `decomp_all` would decompile: both surfaces
  take the same driver discovery defaults, so on a stripped non-x86-64 binary
  the inventory is built with `funcstart_patterns`, `aif`, and the Listing that
  gates them, exactly as a whole-binary run is (DIV-68). What the inventory
  surface does not take is the Listing on an architecture where the Listing
  discovers nothing: on x86-64 it is the decompiling surfaces' default alone,
  because there it changes no-return facts and therefore emitted C, never the
  entry set. An explicit `--option`, and any preset that names one of these
  options, still wins on either surface.

  The `--json` record is one shape for `decomp_all` and `unlace decompile`,
  which renders its one function through the same serializer
  (`crates/unlace-cli/src/decompile_all.rs (result_json)`). A caller can
  narrow it with `--omit` (`crates/unlace-cli/src/decompile_all/omit.rs`):
  each named collection (`aliases`, `line_mappings`, `variables` with
  `stack_objects`, `types`) is absent from every record and listed in a
  top-level `omitted`, so absence is never read as an examined empty
  collection; a document that omits
  nothing carries no `omitted` key and is byte-identical to one rendered without
  the flag. The omission reaches the decompile loop, not just the serializer:
  `--omit variables` skips the variable and stack-object extraction exactly as
  `--no-vars` does, and the markup render behind the line mappings and the
  variables' line evidence (`print_c_with_provenance`) runs only when one of the
  two is still wanted (`decompile_all.rs (Args::wants_provenance)`). `code` is
  the plain render in every case, so it does not change. `aliases` names no
  decompile work: the list is an inventory fact gathered at load time, so
  omitting it only shrinks the record of an entry exporting hundreds of names,
  which keeps its primary `name` and address.

  The full callable-symbol inventory these surfaces share is
  `crates/unlace-console/src/engine.rs (ConsoleProgram::function_entries_canonical)`,
  which yields **exactly one record per function entry address**, address-ordered.
  It exists because the raw symbol stream
  (`crates/unlace-console/src/engine.rs (ConsoleProgram::function_entries)`)
  holds one record per NAME (§0.1), so without it a whole-binary run reports — and
  decompiles — the same function once per name it carries. Each record keeps the
  most informative name and carries the rest as aliases, ranked by
  `crates/unlace-console/src/engine.rs (entry_name_rank)`: a real symbol
  outranks a synthesized dynamic-table name (`_INIT_<i>` / `_FINI_<i>` /
  `_DT_INIT` / `_DT_FINI`,
  `crates/unlace-console/src/engine.rs (is_structural_entry_name)`), which
  outranks a generated placeholder
  (`crates/unlace-console/src/engine.rs (is_generic_placeholder_name)`);
  ties prefer the unprefixed spelling over the underscore-prefixed one, then the
  shorter name, then lexicographic order, so the choice is total and independent of
  symbol-stream order. Name-keyed selection resolves aliases too
  (`crates/unlace-console/src/engine.rs (ConsoleProgram::find_entry_by_name)`),
  so collapsing the records never makes a name stop selecting its function.
  The decompiler's own function symbol for the entry takes the same name:
  `crates/unlace-console/src/engine.rs (ConsoleProgram::read_loader_symbols)`
  installs one FunctionSymbol per address from the first name it meets, so it
  visits each address's names in that rank. Before, it took symbol-stream order,
  and an ELF lists its local symbols first: gcc's `recurse.localalias` beside
  the global `recurse` named every call and the printed definition, which is
  not a C identifier (`tests/stages/loader-name-localalias.toml`).

  A name-keyed selection that matches nothing is then retried as the ADDRESS it
  spells, when — and only when — it is a name this build would MINT there
  (`crates/unlace-console/src/engine.rs (ConsoleProgram::placeholder_name_address)`).
  The decision is made by minting rather than by parsing: the candidate offset is
  rendered in EVERY naming style — `sub_<addr>` (the default), `func_<addr>`
  (upstream) and `FUN_<addr>` (ghidra mode), the three arms of
  `Architecture::name_function` gathered by
  `crates/unlace-console/src/engine.rs (minted_function_names)` — and
  accepted only if one of them comes back as the requested name, so a
  word-addressed space's scaling of the printed offset follows without parsing
  it. All three rather than only the ACTIVE one because `option namestyle`
  decides how a placeholder is PRINTED and a placeholder holds nothing but the
  address whichever vocabulary spelled it; matching one style made the styles
  disjoint name spaces, so a name taken from `unlace functions` — which reports the
  default style and takes no naming option — stopped selecting its function the
  moment a run asked for the other style, and the same binary answered
  `no function matches "sub_15dc"` while decompiling `func_0x000015dc` in full.
  The retry is additionally gated on the address holding
  mapped bytes — the numeric selector's own test — so a name resolved this way
  reaches exactly the function `--addr` on the same address reaches, and every
  other miss keeps its by-name `NotFound`. A binary that really does carry a
  symbol spelled like a placeholder is unaffected: the fallback runs only after
  the name match found nothing. This exists because a placeholder carries no
  information beyond the address while unlace prints them for entries the canonical
  inventory does not hold — a recovered tail call renders `sub_1170(a0)` at a
  call target that discovery folded into the enclosing function, and `unlace
  strings` names a literal's owner from the reference walk's own flow attribution
  (`crates/unlace-cli/src/strings.rs (owning_function)`), which reaches
  starts the inventory never recorded — so the name unlace printed was one the
  by-name selector then refused.

  (unlace, issue #666) A second miss retry covers the ABI decoration the container
  applies to a C identifier. Mach-O stores `int main(void)` as `_main`, so the
  spelling a caller reads in the source is not a name the image carries at all,
  and `unlace decompile <macho> main` missed on an image whose symbol table held
  every name it needed. The decoration is a one-bit property of the container,
  read off its magic at bootstrap
  (`crates/unlace-console/src/engine.rs (bootstrap_from_object_with_isa)`
  → `ConsoleProgram::symbol_underscore_prefix`) rather than guessed from the
  names, so ELF, PE and COFF are untouched: an ELF that carries `_start` and not
  `start` still answers `start` as a miss. The name as GIVEN is tried first and
  the decorated spelling only after it found nothing, so an image carrying both
  `main` and `_main` resolves `main` to `main`. The retry is one-directional:
  a caller who types the decorated spelling has typed a name the image carries,
  and reading `_main` as `main` would invent a decoration rather than strip one.

  (unlace, issue #666) A miss that remains a miss reports what the image DOES
  carry, because the front-end cannot know. `EntryLookupError::NotFound`
  (`crates/unlace-console/src/entry_selector.rs`) carries two facts the
  selector model is the only thing in a position to state: the nearest spelling
  the image holds — the same identifier under a different leading-underscore
  decoration, never a merely similar name
  (`crates/unlace-console/src/engine.rs (nearest_spelling)`) — and how
  many entries carry a name the image supplied rather than one the engine minted
  (`crates/unlace-console/src/engine.rs (named_entry_count)`). Zero of
  the latter is the stripped image, where no name can select and only an address
  can; that, and only that, is what the CLI's "for a stripped binary pass an
  address with `--addr`" is the answer to
  (`crates/unlace-cli/src/decompile.rs (name_miss_hint)`). Before this,
  every by-name miss carried that sentence, so an unstripped Mach-O with all its
  symbols present was reported as stripped. On an
  ARM-family spec the grouping key folds away the Thumb mode bit (`vma & !1`, the
  same normalization
  `crates/unlace-console/src/project.rs (build_asm)` applies to its
  labels), so an `entry` and its `entry|1` twin are one entry; address-keyed
  selection folds it too
  (`crates/unlace-console/src/engine.rs (ConsoleProgram::find_entry_at)`),
  so `--addr` on an odd ARM address reaches the function rather than decoding
  mid-instruction. Both folds are gated to ARM, where an odd symbol address is
  never an instruction boundary; elsewhere an odd address is genuine and is left
  alone. `unlace functions` and wasm `list` report this complete canonical
  inventory, including callable import pointer slots. Unfiltered
  `decomp_all`, and wasm whole-binary runs derive their
  default target set through
  `crates/unlace-console/src/engine.rs (ConsoleProgram::function_entries_executable)`:
  only entries inside a loader section carrying `CODE` are treated as function
  bodies. Import slots remain installed for call naming, prototypes, and generic
  symbol/address lookup. A decompiling selection adds a body check: a known IAT
  slot is refused instead of lifting its pointer bytes, even when its section is
  executable. A caller declaration overrides that classification when the image
  metadata is wrong. A
  loader that publishes no section metadata retains the complete canonical set.

  When a stub and its slot share a name, that same executability test settles the
  SELECTION rather than pruning the inventory
  (`crates/unlace-console/src/engine.rs (ConsoleProgram::lone_executable_candidate)`,
  reached from both name lookups). A dynamically linked image spells an import's
  name on both the forwarding veneer a direct call targets and the IAT/GOT slot
  that veneer reads, so the name matches two entries and every by-name surface
  refused it: `unlace decompile <macho> strcmp` answered `selector "strcmp" is
  ambiguous` for all nine imports of a 26-entry inventory, while `disassemble`
  and `read`, which fall through to the raw symbol table when
  `find_entry_by_name` declines, answered at the pointer word instead — 78 names
  across the vendored PE fixtures listed the slot's bytes rather than the thunk's
  `jmp [slot]`. Exactly one candidate is executable, and it is the only one that
  can have a body, so that one is the answer. Pruning the data row would settle
  the ambiguity too and is wrong: a slot with no veneer — a `__DATA,__got` or
  `__DATA,__nl_symbol_ptr` word, an IAT entry a `call [slot]` reaches directly —
  is the only place its name appears at all, and on one measured Mach-O two of
  nine non-executable rows were lone. The narrowing therefore fires only where a
  veneer exists, and it requires EXACTLY one executable candidate: two
  same-named definitions in different code sections of a relocatable object are
  both executable and keep the ambiguity error, as does every candidate set on a
  sectionless image, where the test reads every address as executable.

  (unlace, issue #667) An ambiguity that survives that narrowing has to offer a
  selector the INPUT has. `.section+0xOFFSET` and `SECTION_INDEX:0xOFFSET`
  resolve against `object_sections`, which a relocatable load fills and a linked
  one leaves empty, so the unconditional "use a section-qualified selector" hint
  sent a caller to a form that could only answer `no function matches` there.
  `EntryLookupError::Ambiguous` therefore carries the same `relocatable` bit
  `Unmapped` already does: the section-qualified hint is for a relocatable
  input, and a linked image is given the address form, spelled out once per
  candidate so the answer is pasteable rather than a grammar to apply. The
  per-candidate line follows the same fact. A relocatable object's definitions
  and an undefined external really do sit at addresses unlace minted, and stay
  labelled `synthetic`; a candidate a linked image maps itself does not, and is
  reported at the address the program runs at. This is
  what makes Mach-O behave the way ELF already did by naming only the PLT stub.
  A **caller-declared** entry (the declared-extent plane below) is kept whatever the section flags say
  (`crates/unlace-console/src/engine.rs (ConsoleProgram::is_declared_entry)`).
  The `CODE` test is a guess about where code lives, and a packer defeats it for
  free by not setting the bit: a NEOLite-packed PE flags all six of its sections
  `INITIALIZED_DATA|READ|WRITE`, `.text` included, so `--define-function
  0x4f7001-0x4f700c=entry` enumerated an 11-byte function that `unlace decompile`
  emitted a body for and that unfiltered `decomp_all` then dropped, answering
  `count: 0` with a null error. A declaration is an assertion rather than a
  candidate, so it outranks the filter; nothing undeclared is lifted with it, and
  the filter is unchanged for every image whose flags mean what they say.

  (unlace) **The run-level discovery verdict is read off that same executable set,
  never off the canonical inventory.** An unfiltered run that found no function
  is reported as the failure it is — non-zero exit, the reason on stderr and in
  the document's `error` field — and the question "found no function" has to mean
  *no body*, because the canonical inventory retains import pointer slots for
  call naming and an image can consist of nothing else. The reported NEOLite PE
  enumerates six imported Win32 names at its Import Address Table and no body at
  all, so `decomp_all` named the cause while `unlace functions` and `unlace
  functions --summary` answered `count: 6` with a null error and exit 0 — the
  packed-image diagnosis the caller can act on, withheld from the two surfaces an
  agent orients with first. All three now ask
  `crates/unlace-console/src/engine.rs (ConsoleProgram::any_executable_entry)`,
  which is `function_entries_executable` decided over an inventory already in
  hand: one section-table walk, no second enumeration. The six names stay in the
  listing beside the error, because a name the packed stub is going to call is
  the answer for that file. A declaration is still what clears the verdict: one
  declared body makes the run a run.

  (unlace) **The native decompile verdict is also read after the selected functions
  run.** Selection succeeded and individual failures were isolated, but a non-empty
  result set with no `FuncResult::code` body is not a usable decompilation. The shared
  `crates/unlace-console/src/project.rs (BatchOutcome)` classifier makes
  `decomp_all` (and `project analyze`) report that state as a run-level error. This is an aggregate verdict, not fail-fast: all text/JSON records
  are finished first; one body keeps a mixed batch at exit
  zero and every failed function remains its own error record. `decompile-graph` does
  not apply it: its document carries each failure in that function's record, and it exits
  zero whenever the document renders. An empty narrowed
  selection has no result set and remains an ordinary filter answer.

  Explicit selection of an entry with **no mapped bytes** — a relocatable
  object's undefined symbol bound to a synthetic extern-area address
  so that calls to it render by name — answers with the entry's nature rather
  than with the lifter's byte-load failure: the shared decompile step probes
  `crates/unlace-console/src/engine.rs (ConsoleProgram::entry_bytes_mapped)`
  first and emits a one-line external-symbol body. The console performs the same
  check before following flow and reports
  `Selected entry is an undefined external symbol` only for entries with
  `UndefinedExternal` provenance. The text CLI recognizes only that diagnostic
  as an external. A named XML symbol outside its byte chunks still fails with
  `Selected entry has no mapped bytes`; a later byte-load error while decoding
  a mapped entry also remains a failure, as it does in JSON output. Because that
  probe reads through the loader's 512-byte staging window, an unmapped address
  just past mapped bytes can pass it; on a mapped-flow-boundary-eligible image it then
  fails in the checked decode with `Instruction bytes at <addr> are not mapped`,
  while an address far from any segment is refused by the CLI selector with
  `address <addr> is not mapped in this input`. A PE IAT slot
  is different:
  its pointer bytes are mapped, so body selection consults the loader's import
  ranges and returns a non-success diagnostic naming the import and slot before
  flow following starts. The mapped-byte probe remains a one-byte read
  rather than a section-flag test, so an address that is mapped but outside any
  `CODE` section (packed code in `.data`, a hand-picked `--addr`) decompiles
  exactly as before. The browser inventory sorts the same entries into its
  imports-and-thunks group off that predicate
  (`crates/unlace-console/src/classify.rs`), which a name test cannot
  do: loader names are demangled (`CellClass::Cell_Coord`) and symbol-table names
  are not. That classifier sits beside the shared project core rather
  than in either front-end because two surfaces answer "what kind of function is
  this" — the browser inventory and the `unlace decompile-graph` document (§9.7) —
  and they must not answer it differently.

  (unlace) **The listing surfaces read the same section flags to choose a view.**
  `unlace disassemble` and its `unlace read` spelling
  (`crates/unlace-cli/src/disassemble.rs (render)`) are one command with
  two renderings of one walk: decoded instructions, or the bytes as a hexdump
  with an ASCII gutter and, under `--json`, the span as one contiguous hex
  string. `--as code|data|auto` selects, and `auto` — the default for
  `disassemble`, where `read` defaults to `data` — decides from the loader's own
  classification of the section holding the start address
  (`crates/unlace-cli/src/disassemble.rs (decide_view)`): a section
  carrying `DATA` without `CODE`
  (`crates/unlace-sleigh/src/loadimage.rs (section_flags)`) holds bytes,
  so it is shown as bytes. Two exceptions keep the inference honest. A target that
  resolved to a discovered function entry is code wherever it was linked, so it is
  never reclassified; and an address in no section the loader published — the XML
  `<binaryimage>` corpus, a raw blob — is silence rather than evidence and keeps
  the instruction listing. Only an inferred flip is explained, on stderr and in
  the JSON `notes`, so `--json` stdout stays one document; an explicit `--as` is
  the caller's decision and is not narrated back at them. This exists because the
  instruction view alone is a wrong answer that reads like a right one: `.rdata`
  and `__TEXT,__const` decode perfectly well into `ADD`/`OR` rows that describe
  nothing in the program, which is what sent two RE-loop testers to `xxd` and
  `objdump -s` (`tests/cli/cli-mode-read-raw.json`).

  (unlace) **The byte view says which of its bytes are the file's** (GH #1379).
  It lists the load image, the bytes the decompiler and the browser's Data tab
  read, and that image is not the file wherever a load-time fixup lands: a
  chained-fixup rebase or an ELF `RELATIVE` slot holds the pointer the loader
  stores rather than the chain word or zero on disk, and a chained bind holds a
  zero where the loader writes another image's address. Showing the file instead
  would turn every rebased pointer back into a chain encoding, so the listed bytes
  stay the image's and every fixup slot the listed span overlaps is reported
  whole (`crates/unlace-cli/src/disassemble/fixups.rs (overlapping)`),
  from the loader's own list
  (`crates/unlace-analysis/src/loader/dynrelocs.rs (fixup_sites)`):
  its kind (`rebase`, `bind`, `relocation`), the symbol a bind names, the value
  the loader stores where the image determines it, the file's bytes and the
  image's. What the listed bytes are there is decided by comparing the two: the
  file's when they agree (also where the file
  already holds the loader's value, as a GNU ld x86-64 `RELATIVE` slot or a `REL`
  or `RELR` one does), unlace's zero placeholder for an unvalued bind whose image
  bytes are zero, and the loader's value otherwise. A span that overlaps anything
  but a rebase whose bytes already are its target also gets one note, on stderr
  and in the JSON `notes`, naming up to three slots; a rebase that still holds its
  chain word or a `RELA` zero is named, since those bytes are
  not the pointer. A relocatable object lists no slots (coverage `none`) although
  its bytes are unlace's relocated layout of it.

  (unlace) **A listing names the branch targets it decoded across, and `--follow`
  decodes from them.** A straight-line walk assumes every byte in the range
  starts an instruction or is inside one; hand-written and obfuscated code breaks
  that deliberately, and the resulting listing is not merely short a row — it
  spells calls and out-of-image jumps the bytes do not contain. So every code
  listing reports the addresses its own instructions branch or call to that no
  row of it starts at (`crates/unlace-console/src/disasm.rs
  (skipped_targets)`), on stderr and in the JSON `notes`. The evidence is the
  listing's own: the fixed flow targets already harvested for the literal-pool
  fold (`crates/unlace-console/src/engine.rs (FixedRefs)`), restricted to
  the listed span, because a branch out of the range says nothing about the range.
  `--follow` (`crates/unlace-console/src/disasm.rs (follow_rows)`) then
  decodes from every address flow from the start reaches, to a fixpoint over
  whatever the newly decoded rows themselves name: one re-anchor is not enough,
  because the instruction at a jumped-to address is commonly another jump over
  another decoy byte. A run steps forward while the instruction has a
  fall-through successor — the `xref_control_flow` last-op rule
  (`crates/unlace-console/src/engine.rs (FixedRefs::harvest)`), where a
  `goto` whose destination is the instruction's own fall-through is not a dead
  end, since SLEIGH gives the x86 `E8 00000000` get-PC idiom its own `goto`
  constructor — and stops at an address an earlier run already decoded, so no
  address is decoded twice and the fixpoint terminates. A run is not stopped by
  bytes an earlier run read as a different instruction: a conditional branch into
  the middle of the fall-through it skips, a jump back into an instruction, and a
  `75 01` hop over a junk lead byte all reach the same bytes along two paths, both
  readings are reachable, and both are listed, so rows can overlap. Clipping the
  later path at the earlier one's rows dropped the branch target outright whenever
  its instruction ran past the next claimed row (GH #1363), and silently ended a
  re-anchored run the first time it crossed one. A row budget (`--count`, or the
  derived-length cap) is spent on the lowest addresses: once that many rows are
  decoded a run continues only below the highest of the lowest that many, so a
  target flow reaches late still gets its row if it is among the rows the listing
  prints. Finding those rows is bounded too: the walk spends at most
  `FOLLOW_DECODES_PER_ROW` (4) decodes per budgeted row plus a small fixed
  slack, because each lower level of a staircase of branch targets displaces
  the rows of the one above and would otherwise cost the whole window; a target
  the walk did not get to is then reported as past the budget. What flow never
  reaches is then filled by the ordinary straight-line walk between the followed
  rows, clipped so nothing crosses into one, which is why `--follow` never lists
  less than the plain listing and both cover the same span. A target still
  without a row is reported with the reason that is true of it
  (`crates/unlace-console/src/disasm.rs (Skip)`): named only by that
  straight-line fill, not decodable, at or past the window's end, or past the row
  budget; the note on what `--follow` re-anchored counts only targets it actually
  started a row at that the straight line walked over. It is off by default
  because it costs a second walk and the straight line is the right answer for
  compiler output (`tests/cli/linear-disassembly-silently-skips.json`).

  (unlace) **A window the caller bounded is answered without the discovery walk.**
  `--count`, `--bytes` and an explicit `start-end` range each bound the listing on
  their own (`crates/unlace-cli/src/disassemble.rs
  (window_is_caller_bounded)`), so such a target does not need the program-wide
  function inventory the whole-binary driver defaults build. It is loaded once
  with the analysis tier's two discovery gates — `listing` and `fast_funcdisc` —
  turned off (`crates/unlace-cli/src/disassemble.rs
  (windowed_options)`), unless the caller named either option, in which case their
  word stands. The walk is deferred, not dropped: the inventory reaches a bounded
  listing through exactly two values, the target's name and whether it resolved to
  an entry, so the windowed answer is kept only when the program named the target
  from a fact it already held AND the view it chose does not depend on there being
  an entry at that address (`crates/unlace-cli/src/disassemble.rs
  (windowed_answer_is_final)`). Anything else — a name only discovery invents, an
  address only it knows, a bare address in a data section — reloads with the full
  bundle and answers exactly as it did before, which is what keeps `unlace
  disassemble sub_1190` from becoming the "no function matches" regression
  `tests/cli/analysis-generated-function-name.json` records. A listing whose
  length is the function extent is never bounded by the caller, so it always takes
  the full walk. The motive is that the walk is priced by the image, not by the
  request: `--mode auto` selects `fast` from 2 MiB up, whose retained
  `fast_funcdisc` pass decodes every executable byte, and on a 9.4 MB PE that is
  99.4% `.text` printing 40 instructions cost 20.1 s
  (`tests/cli/disassembling-40-instructions-takes.json`).
- **`unlace_ghidra`** (`crates/unlace-ghidra/src/bin/unlace_ghidra.rs`) —
  the ghidra-mode process front-end: the stock Ghidra GUI spawns it as its
  decompiler core and talks the burst-framed stdin/stdout protocol
  (`crates/unlace-ghidra/src/protocol.rs`). No `.sla` is loaded in this
  mode; every instruction's p-code, every byte, symbol, and type arrives by
  callback query (`crates/unlace-ghidra/src/client.rs`).
  `registerProgram` builds a live engine `Architecture` over the query-backed
  translator (`crates/unlace-ghidra/src/process.rs`,
  `crates/unlace-ghidra/src/translate.rs (GhidraTranslate)`), and
  `decompileAt` drives the real `decompile_func`, its providers issuing nested
  queries on the still-open command response
  (`crates/unlace-ghidra/src/provider.rs (SharedClient, GhidraLoadImage)`).
  A decompile failure degrades to the incomplete-function response shape so the
  GUI never desyncs.

  (unlace) **The Phase-3 lazy providers** make ghidra-mode consume the program
  facts the host already has. The wire has no enumerate-the-program query, so
  eager pre-population (what the console's analysis commit does) is impossible;
  unlace instead ports upstream's lazy `ScopeGhidra` model to the seams its own
  pipeline reads. `RemoteScope`
  (`crates/unlace-middle/src/infra/remote_provider.rs`) is installed on
  the `Architecture` at registerProgram (after the cspec `<global>` ranges and
  pspec property paints are in — the `lockDefaultProperties` point) and rides
  every per-function `ArchContext`; when present, every global-scope read
  (`crates/unlace-middle/src/substrate/context.rs
  (ArchContext::effective_global_query)`: properties, global names/types,
  containers, callee prototypes, deindirect resolution) and the flow
  environment's callee name / no-return queries
  (`crates/unlace-decomp/src/infra/decompile_drive.rs (ArchFlowEnv)`)
  resolve through it. A miss inside a cspec `<global>`-ranged space fires ONE
  getMappedSymbols query; the `<doc><mapsym>` answer decodes through the
  symbol-family decoder (`decode_mapped_answer`: `<symbol>`, `<function>` with
  its `<prototype>` and `<localdb>` category-0 parameters, `<functionshell>`,
  `<labelsym>`, `<externrefsymbol>`, `<equatesymbol>`, `<facetsymbol>`) into
  `GlobalEntry` records merged over the Database snapshot; a `<hole>` answer
  lands in a negative-cache range list (never re-queried) and its
  readonly/volatile bits paint a local property map that `clear()` rolls back
  to the locked default. Namespace ids resolve once through getNamespacePath.
  A decoded LOCKED signature (typelocked params or a locked-void input) parks a
  `TypeCode` prototype for `query_callee_proto` plus `PrototypePieces` for
  `ActionDefaultParams` and — for the current function — seeds the fresh
  `Funcdata`'s prototype at `decompileAt`, whose display name now comes from
  the mapsym answer (the Java `Function.getName()` echo), getCodeLabel demoted
  to fallback. The decoded `<function noreturn>` fact truncates flow at
  no-return call sites, exactly as the console's analysis facts do.
  Types: registerProgram decodes the wire `<coretypes>` (so unlace's core-type
  ids equal the host's), and a `find_by_id` miss fetches the definition with
  getDataType (`crates/unlace-middle/src/substrate/dtype.rs
  (decode_type, decode_core_types, find_by_id_or_remote)`); composites intern
  an incomplete stub before their fields decode so a self-referential struct
  cannot re-query forever. Comments fill once per flush cycle from getComments,
  filtered by the printer's comment settings (an empty filter issues no query).
  Registers resolve through a query-backed lookup installed on the ghidra-mode
  space manager (`crates/unlace-ghidra/src/translate.rs
  (GhidraRegisterLookup)`) — the mirror of the Sleigh's own installed lookup,
  without which the naming pass misclassifies every register-storage high as
  global data and the output leaks raw `EAX`-style tokens. The pspec
  `<tracked_set>` (e.g. x86-64's `DF = 0`) decodes into the engine trackbase in
  ghidra mode too (`crates/unlace-middle/src/infra/architecture.rs
  (decode_ghidra_tracked_sets)`), resolving register names through the
  query-backed translator, so `ActionConstbase` plants the direction seed.
  Because that lookup is a host query, an undefined name is not a local miss:
  Ghidra's callback throws `No Register Defined`, which the host logs as an
  `Unexpected Exception` with a stack trace before the exception frame ever
  reaches unlace — recoverable on the wire, but visible to the user and
  unsuppressible from this side. So a *speculative* by-name lookup — a pass
  asking "does this language happen to have register X?" rather than resolving
  a name the host itself supplied — must go through the probe seam
  (`crates/unlace-base/src/space.rs (RegisterLookup)`'s
  `probe_register` and `crates/unlace-middle/src/engine/engine_translate.rs
  (EngineTranslate)`'s `probe_register_varnode`) instead of the exact lookup.
  Both default to the exact lookup's `Ok`-to-`Some`, so the standalone Sleigh
  path is unchanged; the ghidra translator overrides them to answer from the
  `nm2addr` cache alone and issue no query. A `None` therefore means "not
  resolvable here", never "this language has no such register" — which is why
  only speculative tests may consult it. The x86 direction-flag assertion
  (chapter 04) is the case this shapes: its `DF` probe still resolves in ghidra
  mode because the pspec `<tracked_set>` sweep above runs first and caches `DF`,
  and every stock x86 pspec carries that set.
  The same absence of a local `.sla` leaves every p-code INJECTION payload
  without a compiled template. Registration still happens — the cspec
  `<callfixup>`/`<callotherfixup>` names, their `incidentalcopy`/`paramshift`
  flags and their parameter lists all decode as usual, and the passes that read
  that metadata are unaffected — but the snippet bodies are never compiled, so
  the two template consumers
  (`crates/unlace-decomp/src/infra/decompile_drive.rs (emit_inject)`)
  fall through to a second translator seam
  (`crates/unlace-middle/src/engine/engine_translate.rs
  (EngineTranslate)`'s `fetch_inject_pcode`). The ghidra translator answers it
  with a getPcodeInject query carrying the live injection context — base
  address, call address, and the sized input/output operand lists, with the
  follow-on address deliberately omitted because the host re-derives it — and
  streams the response straight into the emitter. What comes back is p-code the
  host has ALREADY LIFTED against that context: the ops are stamped with that
  call site's address and bound to that site's storage, so it is not a reusable
  template and must never be cached — two queries for the same payload name
  legitimately differ. A host exception on the query becomes a low-level error
  naming the payload rather than a passed Java exception, so a payload the host
  cannot supply costs that one function and not the whole command. On the
  standalone path the template always exists and the seam is unreachable. The
  reach is wide: `ARM.cspec` and all nine vendored MIPS cspecs declare a
  `setISAMode` `<callotherfixup>` that every interworking branch raises, so
  without the fetch most functions of both architectures fail outright in
  ghidra mode.
  External references resolve through the upstream two-step
  (`ScopeGhidra::resolveExternalRefFunction`): the `<externrefsymbol>` answer
  keeps its resolve address, getExternalRef fires at the POINTER address, the
  returned function materializes at its own entry, and the pointer symbol
  types as pointer-to-code.  The pointer symbol carries `externref` and maps
  the whole pointer, not the single byte of storage Java sends for it
  (`Scope::addMap` sizes an entry by the symbol's bytes consumed), so a read of
  the slot is an external reference to `ActionDeindirect` and a call through a
  PE import slot prints as the import.  A function answer without a declared
  prototype is still typed as code (`FunctionSymbol::buildType`), which is what
  lets `ActionConstantPtr` bind a constant pointer to it and print the
  function's name.  The printer's read-only test for a string literal
  (`PrintC::pushPtrCharConstant`'s `isReadOnly` on the global scope) goes
  through the remote scope as well
  (`crates/unlace-middle/src/infra/architecture.rs
  (Architecture::is_global_read_only)`): the local symbol table is empty in
  ghidra mode, so asking it answered "not read-only" for every string Ghidra
  defines, and each printed as its `s_…`/`u_…` label.  A C++ symbol arrives
  as its bare name plus the host id of its namespace, and the namespace chain
  is printed the way upstream's
  `PrintC::pushSymbolScope` prints it
  (`crates/unlace-middle/src/substrate/namespaces.rs`): a call
  carries the scopes Ghidra's namespace strategy (Minimal by default) needs
  from the calling function's namespace, its own declaration carries its whole
  path, and each scope is a separate token so Java renders the `::`.  The
  name-collision test that can add one more scope asks the host
  (`isNameUsed`) once the function's own locals are ruled out.  Ghidra's Call-Fixup Installer tags a function with a cspec
  call-fixup (`__chkstk` with `alloca_probe`, `_guard_dispatch_icall_nop` with
  `guard_dispatch_icall`, the x86 `__EH_prolog3`/`__SEH_prolog4` helpers,
  `__security_check_cookie`), and Java sends the tag as the `<inject>` of the
  function's `<prototype>` (`FuncProto::decode`).  The decoder resolves it
  against the cspec call-fixups registered at registerProgram and carries the
  payload id on the function's facts and its global entry, so the flow's
  `queryCall` and `ActionDeindirect` (a Control Flow Guard call goes through a
  read-only dispatch pointer) both see an injected callee; the payload itself
  comes from getCallFixup at each call site.  The helper call disappears, and a
  guarded call prints as the indirect call it dispatches.  A function
  answer's RAW name and its `label` stay
  SPLIT (the upstream `Funcdata` name/displayName pair): the raw name is the
  Funcdata identity `HighFunction.decode`'s name echo compares against, the
  label only ever prints (`Funcdata::set_display_name`).  The host's
  per-address tracked registers arrive for real: decompileAt issues
  getTrackedRegisters at the entry (`RemoteScope::tracked_at`, cached until
  flush) and merges the answer OVER the pspec `<tracked_set>` defaults —
  wire values win per register.  A wire/decoder failure inside a lazy query
  negative-caches the address as a one-byte hole for the flush epoch and
  surfaces ONE "Warning:"-prefixed 16/17 line (`RemoteScope::drain_warnings`)
  instead of re-querying unboundedly.  setOptions follows the upstream
  reset-then-apply contract (`Architecture::reset_wire_defaults` + the DIV-77
  preset layer before every decode) because Java delta-encodes the list.
  ghidra-mode also prints a `Unlace v…` plate comment (the release
  `UNLACE_VERSION` bake, `unlace_banner_text`) at the top of every function —
  cache-only, HEADER-typed, rendered by the printer's plate arm
  (`crates/unlace-emit/src/p9_emit/printc/
  (emit_comment_func_header)`), which also renders the host's PLATE comments;
  the standalone pipeline never inserts HEADER comments, so that arm is inert
  there.  `flushNative` clears it all in the upstream order
  (`Architecture::flush_remote_caches`): symbol cache + property rollback +
  the tracked cache, non-core types (`TypeFactoryImpl::clear_noncore`),
  comments, decoded strings.
  `setOptions` decodes the `<optionslist>` for real through
  `crates/unlace-middle/src/p0_knowledge/options.rs (decode_lenient)`
  — every known option applies, unknown elements are skipped whole with a
  "Warning:"-prefixed 16/17 line (DIV-76), and the command always answers `t`.
  registerProgram also applies the CLI `aggressive` ENGINE-TIER preset (the
  GUI has no `--mode` surface) and flips address-derived fallback naming to the
  Ghidra GUI convention `FUN_`/`DAT_`/`LAB_` (DIV-77) via
  `Architecture::unlace_name_style` — unlace's angr-style local naming stays on.
  None of this touches the standalone path: no provider installed means every
  seam takes its frozen-snapshot branch, byte-identically.

  (unlace) **The Phase-4 full response encode** makes the `decompileAt` answer
  carry everything the native GUI features consume, in the upstream child
  order (`Funcdata::encode`,
  `crates/unlace-middle/src/substrate/funcdata_encode.rs`): the base
  `<addr>`, the `<localdb>` symbol scope, the `<ast>` (savetree), the
  `<highlist>` (savetree + high-level on), the `<jumptablelist>`, and the
  `<prototype>`.  `<localdb>` is `ScopeLocal::encode`
  (`crates/unlace-middle/src/p6_variables/varmap.rs`) over the
  function's private symbol database
  (`crates/unlace-middle/src/p0_knowledge/database.rs
  (Database::encode_scope, Symbol::encode_header, SymbolEntry::encode)`):
  every `<symbol>` carries its NONZERO id (internal `SYMBOL_ID_BASE`-range for
  unlace-invented symbols; Java's `HighSymbol.decodeHeader` throws on 0), every
  `<mapsym>` at least one storage entry (`<addr>`/`<hash>` + its uselimit
  `<rangelist>`), parameters their `cat=0` + slot `index` + exact storage (the
  Java rename path re-commits the whole signature when these disagree with the
  database), and the `<scope>` opens positionally with `<parent>` +
  `<rangelist>` because `LocalSymbolMap.decodeScope` skips both blind.
  Because unlace's naming pass binds plain strings (`unlace_name`) instead of the
  C++ `ActionNameVars::linkSymbols` Symbol objects, two mechanisms supply the
  ids the wire needs. First, the naming pass RECORDS the bind it actually made
  (`HighVariable::unlace_link_symbol`,
  `crates/unlace-bandb/src/p6_variables/coreaction_cleanup.rs`) when
  a high resolves to a covering localmap entry — and, for a `&symbol`
  REFERENCE, the identity of the Symbol referred to
  (`HighVariable::unlace_ref_symbol`, set by `Funcdata::link_symbol_reference`,
  the port of C++ `Varnode::setSymbolReference` →
  `HighVariable::setSymbolReference`). That second record is what a stack
  aggregate reached ONLY through `&sym` — a `char v [16]` passed to `memcmp`,
  whose entire HighVariable is the constant `PTRSUB` offset operand and which
  therefore owns no storage to re-derive a Symbol from — is declared off; it is
  read for the declaration only, because such a high encodes
  `class="constant"`, where Java's `HighConstant.decode` does nothing with a
  mapped local symref. Second, an encode-time link
  pass (`Funcdata::unlace_link_high_symbols`) gives every REMAINING named high a
  **wire-only symbol**
  (`crates/unlace-middle/src/p0_knowledge/database.rs (WireSymbol)`):
  a mapped one at its storage when nothing covers it, or — when a Symbol does
  cover the storage yet the naming pass declined the bind as a CONFLICT (the
  narrower addr-tied return over a wider scalar parameter; the float8 lane over
  a float4 param) — a data-flow-HASHED one, upstream's `buildDynamicSymbol`
  answer. The encode never re-derives a container binding itself: doing so
  would hand a conflict-separated high the parameter's id, and a rename from
  that variable's token would rename the parameter. Wire symbols are encoded
  into `<localdb>` and referenced by `<high symref>`, but never enter the
  analysis scope — which is what lets the pass run BEFORE the markup is
  printed (so `<vardecl symref>` carries the same ids) without changing a byte
  of the emitted C. The `<highlist>` (`Funcdata::encode_high`, the
  `HighVariable::encode` port: `repref` = name-representative create-index,
  the five-way `class` rule, `symref` + partial `offset`, the type reference,
  one instance `<addr ref>` per member) therefore points only at ids the
  just-encoded `<localdb>` resolves — a symbol the encode skipped defensively
  is withheld from `symref` too (`Database::encodable_symbol_ids`, and
  `WireSymbol::is_encodable` for the wire ones: a 0-sized data-type at MAPPED
  storage is the `MappedEntry.decode` throw, so such a high takes the hashed
  shape instead), because an orphan reference is the Java hard-throw the skip
  exists to avoid.  The markup's `<vardecl symref>` passes the SAME filter and
  falls back to the create index when it fails — an unresolvable declaration
  reference is not a throw (`ClangVariableDecl.decode` logs and returns) but it
  is a dead rename on that line, which is the whole point of the attribute.
  Globals echo the REAL host database id delivered by
  getMappedSymbols (`GlobalEntry::symbol_id`,
  `crates/unlace-middle/src/substrate/context.rs`) and NEVER a
  fabricated one — an unknown id omits `symref` (Java warns and falls back to
  address-keyed rename) rather than silently renaming the wrong symbol.  Type
  references marshal through the `Datatype::encode_ref` port (chapter
  [05](05-types.md)); the prototype through `FuncProto::encode` (chapter
  [04](04-calls-and-prototypes.md)).  The `<jumptablelist>` re-uses the ported
  `JumpTable::encode` and is emitted INDEPENDENTLY of savetree — the switch
  analyzer asks `noc`+`notree`+`jumpload` and consumes only this list; the
  session's jumpload toggle reaches recovery as the upstream
  `FlowInfo::record_jumploads` flowoptions bit, applied per-decompile in
  `crates/unlace-ghidra/src/process.rs` so the setOptions baseline
  reset can never strand it.  Under action `paramid` with parammeasures on,
  the doc contains ONLY `<parammeasures>`
  (`crates/unlace-decomp/src/infra/paramid.rs
  (ParamIDAnalysis::encode)`, the `<rank>` child always on — Java throws
  without it); otherwise an optional `<parammeasures>` precedes the function
  pair.  The markup `<function>` is rendered BEFORE `fd.encode` runs (the
  link pass must not perturb the printed C) and spliced after the syntax tree,
  keeping the upstream document order.
  The rename/retype PERSISTENCE loop closes the circle: a GUI edit is a DB
  write (`HighFunctionDBUtil.updateDBVariable`) followed by an event-driven
  re-decompile whose getMappedSymbols answer now carries the edited local in
  the function's `<localdb>` (Java `LocalSymbolMap.grabFromFunction`).  unlace
  decodes those non-parameter locals
  (`crates/unlace-middle/src/infra/remote_provider.rs
  (RemoteLocalVar)`) and seeds them into the fresh `Funcdata` along FOUR
  channels, chosen by the two bits Java sets — the storage class and the
  typelock:
  a mapped, TYPELOCKED local (a retype — Java sends `typelock=false` only for
  `Undefined` types) seeds as a real mapped/usepoint symbol
  (`Funcdata::seed_mapped_symbols` / `Funcdata::seed_usepoint_symbols`,
  surviving restructure's typelock-keep rule); a mapped, namelocked-only local
  (a plain rename) — which C++ itself never keeps as a Symbol — stages as a
  NAME RECOMMENDATION (`Architecture::unlace_pending_name_recs` →
  `Funcdata::seed_name_recommendations`), the `ScopeLocal::nameRecommend`
  mechanism of chapter [06](06-variables-and-merge.md) §6.4; and the same two
  cases in DYNAMIC (`<hash>`) storage — the class Java writes for every
  variable that `requiresDynamicStorage`, i.e. unique-space representatives and
  `splitOutMergeGroup` products — seed as a dynamic Symbol
  (`Funcdata::seed_dynamic_symbols`) or a DYNAMIC name recommendation
  (`Architecture::unlace_pending_dyn_recs` →
  `Funcdata::seed_dynamic_recommendations`, applied through
  `DynamicHash::find_varnode` by
  `Funcdata::unlace_apply_dynamic_recommendations`).  Dropping the hash-storage
  half would silently revert renames of exactly the register/temporary
  variables users rename most.  The host's declared prototype MODEL and its
  EXACT committed parameter storage ride along too
  (`Architecture::unlace_pending_proto_model`,
  `Funcdata::apply_locked_prototype_with_model`, and the decoded cat-0
  storage threaded into `Funcdata::apply_mapped_params`, whose slots are
  counted in the SAME compacted basis `RemoteProto::to_pieces` builds).  The
  storage echo is the load-bearing half: Java's `checkFullCommit` compares the
  parameter COUNT, each `categoryIndex`, and each storage — never the model
  name — so a unlace-rederived storage or a slot skew force-rewrites the user's
  signature on the next rename.  The model rides along because the storage unlace
  would otherwise derive comes from it, not because Java inspects it.  Those
  echoed pieces carry the `ParameterPieces` lock bits (`TYPELOCK|NAMELOCK`),
  never the same-named `varnode_flags` ones — the two namespaces share no bit,
  and `apply_mapped_params` re-`setParam`s each slot WHOLESALE after the
  prototype channel has already locked it, so unlocked pieces here silently
  unlock the whole signature (`FuncProto::isInputLocked` reads slot 0's
  typelock) and the host's declared types and names get re-derived instead of
  applied.

(unlace) **Locating the engine and the specs.** `unlace` is the whole toolchain
(`crates/unlace-cli/src/paths.rs (decomp_dbg, slacomp, specs_dir)`). The
decompiler console and the SLEIGH compiler are library entry points
(`crates/unlace-console/src/consolemain.rs (main)`,
`crates/unlace-slacomp/src/slacompmain.rs (main)`) that the `decomp_dbg`
and `slacomp` binaries and `unlace`'s own hidden `decomp_dbg` and `slacomp`
subcommands all call, so `unlace decompile`, `unlace catalog` and `unlace specs` launch
the running `unlace` again rather than look for siblings — a separate binary is used
only when `UNLACE_DECOMP_DBG` or `UNLACE_SLACOMP` names one. The child is still a
separate process, which keeps the per-run memory limit and crash isolation the
console had as its own binary. A release `unlace` also carries the compiled SLEIGH
tree (cargo feature `embed-specs`, an `include_bytes!` table that
`crates/unlace-cli/build.rs` generates from every file under `specs/`
except the SLEIGH sources). The engine reads specs only through plain `std::fs`
path reads — the same contract the WASI front-end relies on — so the table is
unpacked rather than read in place
(`crates/unlace-cli/src/embedded_specs.rs (unpack)`): into
`specs-<id>` under the per-user cache directory, falling back to the system temp
directory, where `<id>` hashes every path and byte of the table. Each unpack is
written to a private staging directory and renamed into place only after its
`.complete` marker is written, so a reader never sees a partial tree, concurrent
first runs settle on one copy, and a tree without the marker is replaced. Creation
and repair hold an exclusive file lock for that content ID and recheck the marker
after acquiring it. This prevents concurrent repair from deleting a newly
published tree and avoids duplicate unpacking. The sibling lock file remains on
disk so all writers lock the same file; the operating system releases the lock
when its handle closes, including on process exit. A caller waits at most 30
seconds for the lock, then moves on to the next cache location, so a stopped or
hung holder cannot hang every later run. A release whose specs did not change
reuses the finished tree without acquiring the lock.

The spec root resolves in this order: `UNLACE_SPECS`, then `UNLACE_ROOT`'s `specs/`,
then the built-in tree, then the first directory that holds a
`Ghidra/Processors` tree among the checkout's `specs/`, a `specs/` inside or next
to the directory holding `unlace`, and the current directory's. A checkout build is
recognised by its path, `<root>/target/[<triple>/]<profile>/unlace`; any
other directory has no repo root, and popping three parents off it lands on a path
that exists nowhere, so the pop is refused rather than reported. The
environment overrides (`UNLACE_ROOT`, `UNLACE_SPECS`, `UNLACE_DECOMP_DBG`,
`UNLACE_SLACOMP`, all documented in
`docs/cli.md`) win over everything else. A probe that finds nothing names the
directories it looked in and why a built-in tree could not be unpacked: a missing
SLEIGH tree is reported where it is resolved rather than as the engine's
downstream `No sleigh specification` — which reads as a problem with the binary.

`unlace specs --diff` is informational: it writes verification guidance without
starting a compiler (`crates/unlace-cli/src/specs.rs (run)`). It identifies
pinned Ghidra compiler element-stream comparisons separately from decompiler
behavioral assertions; neither substitutes for the other.

(unlace) **Compiler filenames.** The single-file `slacomp` command accepts one input
and at most one output filename. It appends `.slaspec` or `.sla` when the filename
has no extension; dots in parent directories do not count. Explicit matching
suffixes, including the filenames `.slaspec` and `.sla`, are accepted unchanged,
while other filename extensions are rejected. With no output argument it writes
the input's sibling `.sla`. Extra positional arguments fail before compilation.
Both filename arguments use the same normalization rule
(`crates/unlace-slacomp/src/bin/slacomp.rs (with_extension)`).

(unlace) **Compiler exit status.** `slacomp` exits 0 only when every spec it was
asked for compiled and its `.sla` exists. An unrecoverable error (a parse or
consistency error, a symbol redefinition, an unwritable output) prints its
message, writes no `.sla` and exits 2; a compiler result of 0 whose output file
is missing is a failure too. Under `-a` every spec is still attempted, and when
any fails the run ends with `N of M slaspec files failed to compile:` and their
paths on stderr and exits 2. No status maps to 0 by truncation
(`crates/unlace-slacomp/src/slacompmain.rs (main)`).

The compiler's `-y` flag selects the XML debug encoding in both single-file and
recursive (`-a`) modes. After successful parsing and compilation, the driver
chooses the XML encoder or the default compressed binary encoder according to
that flag; filename selection and write-error handling are the same in both
modes (`crates/unlace-slacomp/src/slgh_compile.rs (run_compilation)`,
`crates/unlace-slacomp/src/encode.rs (encode_to_xml_bytes)`).
The symbol and constructor encoding path retains the `OpcodeEncoder` interface
so each encoder chooses its own opcode representation: names in XML, signed
integer values in binary. Treating every encoder as binary would produce numeric
XML attributes where Ghidra expects names
(`crates/unlace-sleigh/src/sleighbase.rs (encode)`,
`crates/unlace-sleigh/src/slghsymbol.rs (SleighBaseTrans)`).

The corresponding decoding path retains `OpcodeDecoder` through symbol tables,
subtables and constructor templates. XML opcode names and packed opcode values
therefore use the existing format-specific readers, including their validation.
The shared ID table in `crates/unlace-sleigh/src/slaformat/ids.rs` defines
every SLA element and attribute once and supplies the complete XML registration
list. Existing `sla` import paths re-export that table. `SleighBase::registry`
builds its XML name lookup on demand; binary decoding uses numeric IDs directly.

Encoding borrows the existing constructor-template slice through the symbol
table, symbols and constructors. It preserves main-section and named-section
order, skips absent sections without renumbering later sections, and reports
invalid handles before reading a template. The mutable `SleighBaseTrans`
callback is used only while decoding new templates. Encoding therefore needs
neither a mutable adapter nor a copy of the template collection.

The compiler's `with` stack owns each block's parsed context changes. Every
enclosed constructor receives copies in outer-to-inner block order, followed
by its local changes. Closing a block removes its assignments from subsequent
constructors. These copies pass directly to the constructor; they do not need
temporary handles in the parser's context-change arena.

Compiler diagnostics for a constructor resolve its stored source-file index
and line number. Consistency checks and section finalization share this lookup,
so included-file diagnostics keep the constructor's location after parsing
returns to the parent file. No separate constructor-location map is maintained.

Constructor patterns are built one operand at a time, in operand order, and an
operand whose disassembly action is a bare operand (`[ idx = fld; ]`) takes
that operand's pattern. When the named operand is the operand itself
(`[ idx = idx; ]`) or comes later in the order, its pattern does not exist yet,
so the compiler rejects the constructor with
`idx: operand is defined as itself or an operand that follows it`, as Ghidra's
compiler does with `operand idx has an issue`. Listing the source operand first,
or writing an expression such as `fld + 0`, compiles
(`crates/unlace-sleigh/src/slghsymbol.rs (build_constructor_pattern)`,
`crates/unlace-sleigh/src/slghpatexpress.rs (gen_min_pattern)`).

The consistency checker rejects a temporary that is read exactly once and
written exactly once in the same semantic section when the read precedes or
occurs in the write operation. This fatal error propagates through constructor
optimization and the compiler pipeline before encoding can produce an image.
The CLI prints the error's explanation and exits with status 2. A correctly
ordered write and read remains eligible for copy propagation.

Consistency checks borrow template varnodes and their size and offset fields.
Selecting a copy-propagation rule and reporting unused temporaries iterate the
existing records in increasing offset order, without copying their keys into
a separate collection. Only a selected rule is copied out of the read-only
search; applying it retains the owned varnode copy needed to rewrite an operation.
Overlapping temporary records are borrowed while computing their combined span
and read/write counts, then the map entries are replaced by the merged record.
Both traversals visit existing definitions in order and the new record last;
coalescing does not build an owned copy of the records.

After consistency checking, the compiler checks whether different operands of a
constructor can export the same temporary storage. It follows subtable exports
and re-exports, including the temporary used by a dynamic export, while ignoring
constant and register exports. Each operand traversal visits a symbol once.
Constructors without a main template, with fewer than two operands, or containing
only build directives are skipped. The compiler reports at most one collision
per constructor and a total count; `slacomp -c` adds the conflicting operand names
and constructor location. These warnings do not change the compiled image.

Both compiler constructor-building entry points use the same complete
finalizer. The entry point accepting a section vector owns it directly; the
parser-arena entry point takes the vector from its slot before delegating.
Finalization borrows this local vector while validating its sections, then
attaches valid templates and context changes. Scope cleanup runs after either
success or a validation error, including constructors without semantic sections.

Parser constructor handles index the runtime's `ConstructorRef` values, which
carry a table identity and an index within that table. Driver helpers pass this
reference through operand creation, section finalization and diagnostics instead
of maintaining a second pair representation. Section checks borrow the existing
operand list. Inherited pattern composition walks the `with` stack directly,
from inner to outer blocks, before combining each outer pattern with the result.
Address-space lookups use the `PcodeCompile` override-or-base policy for both the
parser's expression builders and `CompilerHost` callbacks; the existing public
setters and parser handle types are unchanged.

Pattern construction borrows the equation arena while updating the symbol table.
Later handmap and decision-tree passes traverse the existing table list. When
crossbuilds require extra unique-space offset bits, the compiler updates each
referenced template in place: root table first, then declared subtables, with
each constructor's main section before its named sections. Missing sections are
skipped. The pass does not copy table or template-handle lists, move templates
out of their arena, or alter templates without a constructor reference.
Register-name collision checking likewise walks the global scope directly and
borrows each register's spelling while forming its uppercase comparison key;
collision order and the `-s` policy remain unchanged.
The decoder rebuilds runtime register cross-references from the encoded symbols.
It walks global symbols directly in name order, copying names only for stored
registers, user operations and duplicate-register reports. Duplicate storage
keeps the first register name and reports the later name before that original
name. Context registration and re-registration use the same scope order and
stop at the first error, retaining registrations and cross-references already
completed.

Context values and change masks have matching word counts. Resizing preserves
existing words, zeroes new words and reuses buffer capacity. Partition copies
preserve values and clear explicit-change masks. Context-cache hits refetch the
current database slice; misses update the cached space and bounds before
copying the database's word count into the caller's buffer.

Register-name lookup borrows the selected name until the caller constructs its
return value. The base API returns an owned byte vector; both the native engine
and register snapshots form strings directly from the borrowed bytes. Exact
lookups retain the storage-key comparison;
containing-register lookups retain their address-space identity checks,
same-offset fallback and wrapping bounds. Misses remain empty. Invalid UTF-8
still uses replacement characters in string results.

P-code construction appends default varnodes as a single batch, retaining stable
pool indices and reusing allocations between instructions. Both direct and
dynamic inputs generate their storage location before any auxiliary load; a
pointer adjustment preserves the original queued operation before replacing it
with the addition. Relative labels update one varnode at a time, retaining
wrapping offsets, size masks and partial updates when a later label is missing.
Queued p-code operations pass borrowed varnode slices to the emitter, retaining
stored space-index constants. An unimplemented template is reported from the
failing context's base constructor, with that context's address and the total
instruction length including delay slots.

Memory-state register setters borrow the varnode's address-space handle for the
write. Bank lookup checks the space index once; absent, negative and out-of-range
indices remain unmapped, and constants still read as their own offsets.

XML load images prune redundant chunks in address order, comparing space
identity and wrapping inclusive endpoints. Each surviving original chunk gets
up to 512 zero bytes of padding, bounded by the next chunk and the end of its
space; newly inserted pads are not visited again in the same pass. Encoding
writes lowercase hex directly into the content string, with a leading newline,
a newline after every twentieth byte and a final newline. Decoding retains its
signed-byte stopping rules and permissive digit arithmetic, skipping whitespace
only before each pair. These rules are implemented in
`crates/unlace-sleigh/src/loadimage_xml.rs`.

XML image relocation uses the same ordered operation for byte chunks and
symbols. The signed adjustment is scaled by each address space's word size,
truncated to a signed 32-bit byte offset, then added with address wrapping.
Colliding keys keep the last value visited in the original address order.
Chunks are relocated before symbols; read-only markers and the symbol cursor
keep their existing addresses.

Named register bit ranges with byte-aligned ends use ordinary varnodes at the
appropriate byte offset for the declared endianness. Other ranges register a
compiler-only bitrange symbol holding the parent register, least-significant
bit offset and width. Existing bitrange expression and assignment builders
lower reads and writes; symbol-table cleanup removes these aliases before
encoding. Zero-width and out-of-bounds ranges retain their existing errors.

The three attachment directives share duplicate reporting and the replacement
loop for pattern-value lookup, table-size validation and symbol construction.
Duplicate entries are removed in their original order, preserving the selected
warning symbol. Variable attachments check register widths after the duplicate
warning and before replacing symbols. Each directive keeps its existing table
representation, diagnostic labels and public entry point.

Symbol cleanup takes ownership of removed arena slots and uses their existing
names and operand lists. Macros and unused subtables lose their operand locals;
non-operand locals and empty non-global scopes are also discarded. Retained
symbols stay in place until compaction. The compacted ids update scope name
bindings as well as parent scopes and symbol references, so name lookup and
scope iteration remain consistent with numeric lookup after repeated cleanup.

Symbol insertion gives the scope map one owned name and borrows the stored
symbol's name when reporting a duplicate. A rejected duplicate still occupies
its assigned slot while the original scope binding stays intact. Replacing a
symbol updates that binding directly, including when the replaced slot came
from a rejected insertion; its id and scope are preserved.

Expression copies in operands and context changes remap embedded operand
references after symbol compaction or constructor operand reordering. Both
remappers use one left-to-right walk. Table-id callbacks run once per reference;
completed updates remain if a later callback panics. Index remapping leaves
negative and out-of-range indices unchanged.

Pattern construction borrows completed constructor patterns while folding their
common subpattern and populating decision nodes. Context validation borrows the
constructor's changes. Each decision node still owns its simplified patterns,
moving the simplifier's result directly into the node. Source patterns and
context changes remain owned by their constructors.

Snippet expressions have no built-in `new` operation. The byte lexer treats
`new` as an ordinary identifier, resolved through local and language symbols.
Clearing a snippet removes its result, diagnostics and
non-space locals, including `inst_dest` and `inst_ref`, while preserving space
symbols and the temporary base.

Runtime context application borrows the constructor's commands and expressions.
Commands run in stored order against the mutable parser context; evaluation
stops at the first error without undoing preceding local updates or queued commits.

Runtime handle resolution borrows operand expressions and result templates from
its immutable SLEIGH tables. It writes computed handles to the parser context;
if evaluation fails, earlier handle updates remain in place.

Operand-value evaluation borrows explicit defining expressions and owns the
expressions returned by defining symbols. Its synthetic walker stores only an
instruction offset: the referenced operand's offset when its constructor is
on the current path, otherwise the current node's offset. Instruction reads
use that offset; context reads retain the local parser context, and address
values use the cross context when supplied. Missing definitions evaluate to
zero; nested operand references from the synthetic walker are rejected.

Constructor operand patterns use the defining symbol when present. Otherwise,
pattern generation borrows the operand's defining expression without copying
its tree. The operand retains ownership of the expression throughout the build.

Token-pattern concatenation shares the existing minimum-length calculation
and performs one final intersection with a nonnegative alignment shift.
Interior-ellipsis cases use zero shift; invalid interior or double ellipses
retain their existing rejection order. True patterns use the same constructor
as boolean patterns, with no tokens or ellipses.

Aligned instruction patterns intersect and find their common subpattern from
borrowed blocks. Blocks are normalized when constructed or decoded, so a zero
alignment shift needs no copied block or additional normalization.

Block normalization removes leading zero mask words, shifts mask and value
words together past leading zero bytes, and truncates words after the final
nonzero mask. Fixed-width bit counts determine the leading and trailing byte
padding. Always-true and always-false blocks retain empty storage and zero
offset; ordinary blocks retain the same significant byte span.

Mask and value reads share one word extractor, preserving unsigned word-index
conversion, zero fill outside the stored words and masked shift counts.
Specialization, identity and intersection resolution compare instruction then
context constraints with the same short-circuit order and absent-block rules.

OR-pattern simplification uses the same conservative truth query as callers:
one alternative must itself be always true. The query for unconstrained
instruction bits still requires every alternative to qualify. Block comparisons
bound each positive remaining span to one word and retain the existing maximum
extent.

Expression evaluation uses one arithmetic traversal for runtime walker values
and compiler leaf substitutions. Each mode supplies its leaf reader; both visit
left before right, stop at the first leaf error, and retain wrapping arithmetic,
masked shift counts and the existing division behavior. A failed substitution
retains the cursor progress made before the error or panic.

Token alignment compares matching prefix or suffix slices in the required
direction, retaining the first mismatch and ellipsis error order. Reverse
alignment sums unmatched token sizes from right to left. Common subpatterns
copy the shared prefix or suffix once, retaining token metadata and the same
ellipsis flags; combining patterns leaves both inputs unchanged.

Decision nodes enumerate compatible branch values in ascending order without
building a temporary list. Terminal nodes sort pattern indices by specialization
while retaining the original patterns for conflict checks. The sorted prefix
determines each insertion point; conflict resolution still identifies entries
by matching pattern values and constructor ids. Once checking finishes,
patterns move into their final order. Sorting does not copy pattern trees or
search copies to recover their indices.

Field selection reuses a bounded counter array for candidates up to eight bits
wide. Each score resets only the candidate's bins; fixed-pattern counts, entropy
arithmetic, candidate order and tie-breaking remain unchanged. Each pass
explicitly examines context fields before instruction fields. Root and child
nodes both start from the same default state.

Runtime constructor resolution and matched-pattern capture share one decision
walk. The matched leaf supplies both the constructor id and the precise pattern
needed for instruction masking. Id-only callers borrow the leaf without cloning
its pattern. Non-subtable symbols use the same index validation in both APIs.

Syntax construction examines the last display piece once. Standalone whitespace
chunks normalize to one space, adjacent literals coalesce, and operand pieces
keep their boundaries. Empty chunks are ignored; the first-whitespace index is
recorded before deciding whether a chunk merges with the previous piece.

Constructor printing shares literal and operand-piece handling across full
text, mnemonic and body output. Each entry point retains its piece boundaries
and flow-through operand dispatch. Literals retain lossy UTF-8 conversion;
operand references retain the existing validation. Constructor-level failures
keep partial text and walker progress. The public assembly string wrapper
still clears both output strings when an error is returned.

Pattern-building failures report the accumulated reasons. Subtable errors
identify the table at its source location, and unreferenced-table warnings
include its name. Decision-tree errors retain both constructors' table-qualified
references, so equal local constructor ids in different tables remain separate
errors. Reports identify both source locations, including included files.
Identical patterns are always errors; unresolved overlaps are reported when
strict conflict checking is requested with `-l`.

Finalized macro templates are shared immutably between their symbols and the
compiler's expansion table. Expanding a macro borrows this shared definition
and creates independent output operations for parameter substitution and label
adjustment. It does not copy the entire definition first. The expansion table
contains only completed definitions; an invalid macro index still rejects the
expansion.

(unlace) **Mixed builds.** The engine binary `unlace` runs can come from a different
build than `unlace` itself (an override naming another install, or a sibling left
behind when only `unlace` was rebuilt), and nothing in the output shows it. So every
spawn of `decomp_dbg` or `decomp_test_dbg` exports the parent's identity as
`UNLACE_PARENT_BUILD`
(`crates/unlace-console/src/buildstamp.rs (identity, answer_parent, report)`).
The child compares it with its own before reading its arguments and, only when the
two differ, writes one `unlace-build-mismatch: <identity>` line to stderr. `unlace`
removes that line from the captured stderr before anything reads it and prints one warning per
process naming both paths, both identities, and the flag or variable that chose the
child. Stdout is not involved, so no transcript, datatest result or `--json`
document can be disturbed, and a child older than the handshake simply ignores the
variable. The variable name and the reply prefix are read by builds that differ by
definition, so they stay fixed.

An identity is the version `unlace --version` prints plus a hash of the selected
child's production source graph, the workspace `Cargo.toml` and `Cargo.lock`
(`crates/unlace-console/build.rs`). `decomp_dbg` is rooted at
`unlace-console`; `decomp_test_dbg` is rooted at `unlace-harness`, so runner-only
changes cannot masquerade as a matching test binary. `tests`, `benches` and
`examples` are excluded and CR bytes are skipped. The version alone cannot tell
two source builds apart, since both report the workspace Cargo version. A git
commit would miss uncommitted edits and needs a `.git` that a source tarball
lacks, and a per-build nonce would make a checkout's debug `unlace` disagree with
its release child. A content hash has none of these problems. Every included
input is a Cargo rerun trigger and an unreadable input fails the build rather than
silently weakening the identity. `unlace-cli`'s own sources are outside both hashes:
they are not part of either child.

(unlace) **Loading a spec.** A `.sla` is a zlib stream behind a `sla\x04` header,
inflated and checksum-verified in full before a single element is decoded
(`crates/unlace-sleigh/src/slaformat.rs (FormatDecode::ingest_stream)`).

(unlace) **Subtables and operands on first use.** Most of a `.sla` is its
subtables: the constructors, their `<construct_tpl>` p-code templates and the
`<decision>` trees that pick among them (x86-64: 9,121 constructors, 80% of the
inflated stream, nearly all of them in the one `instruction` table), then the
`<operand_sym>` contents of those constructors' operands (26,603 of x86-64's
30,579 symbols), and a run resolves a few dozen constructors. The load
therefore keeps the inflated stream
(`crates/unlace-sleigh/src/lazysla.rs (SlaSource)`) and walks the symbol
contents once with a flat cursor that reads nothing but record boundaries
(`crates/unlace-sleigh/src/slascan.rs (Scan::skip_element_with)`): every other
symbol is copied out and decoded at load as before, each `<operand_sym>` is
reduced to its id and byte range, and each `<subtable_sym>` to the byte range
and template count of each constructor and the root decision node's field and
children ranges (`crates/unlace-sleigh/src/lazysla.rs (Layout::walk)`). The
symbol headers (name, id, scope) are read with the same cursor
(`crates/unlace-sleigh/src/slghsymbol.rs (SymbolTable::scan_symbol_header)`)
and checked and inserted as the packed decoder's path checks and inserts them.
The regular decoders then run over the recorded byte ranges the first time
something is read: a constructor when it is resolved, printed or built
(`crates/unlace-sleigh/src/lazysla.rs (LazySubtable::constructor)`), which also
keeps its templates' bytes in their handle slots; a template when the p-code
builder or an exported operand needs it
(`crates/unlace-sleigh/src/lazysla.rs (SlaSource::template)`); a decision node
when a resolution walks through it (`crates/unlace-sleigh/src/lazysla.rs
(LazyDecision::node)`), a terminal node whole and an inner node as its field
plus pending children; an operand symbol when the table hands it out
(`crates/unlace-sleigh/src/slghsymbol.rs (SymbolTable::symbol)`: every lookup
by id or by name passes through it, so the symbol's payload accessors stay
infallible and a corrupt operand is reported by the lookup). Template handles
are allotted in stream order by the load
walk, so they are the ones an eager decode allots; an `OperandValue` inside a
constructor is validated against the live count of its own table and the
`numct` of every other, as the eager decode validates it against the tables
decoded so far. Constructor bodies and decision trees carry no address-space
attribute, so they decode against an empty manager; templates decode against
the engine's own, whose spaces keep the indices the `.sla` gave them. So every
value is the one an eager decode makes, whenever it is made; encoding a lazily
loaded spec decodes all of it first, and `SleighBase::has_context_commits`
answers from the load walk (a `<commit>` child seen under a constructor)
without decoding. The one visible difference is when a corrupt element is
reported: at its first use instead of at load. `UNLACE_SLA_LAZY=0` decodes
the whole `.sla` at load, as an XML decoder always does.

The walk is skipped when the `.sla` cache's uncompressed copy carries its
result: `crates/unlace-slacomp/src/slacache.rs (read_image)` appends the
encoded layout (`crates/unlace-sleigh/src/lazysla.rs (index_raw_image)`:
every range above, the header and content offsets, the template count and the
commit flag, as LEB128 integers) and a trailer naming the stream's and the layout's lengths to the
`.slr` it writes, in the same rename as the stream, so the two cannot drift
apart; a copy from before layouts were kept gets one on its next read.
`SlaStream::inflate` reads the layout back when the trailer is present and its
lengths add up, and walks the stream otherwise (a compressed `.sla`, a
Ghidra-built one, a small image without a copy). The eager decoder takes the
stream part of such an image and ignores the layout.
The decompressed buffer is then *handed* to the packed decoder rather than
copied into it (`crates/unlace-base/src/marshal.rs
(PackedDecode::ingest_owned)`): the inflate buffer becomes the decoder's leading
byte chunk as it stands, and only the trailing partial chunk is copied, to carry
the `ELEMENT_END` pad that ends the input one byte past its last. Where the
chunk boundaries fall is not observable — a Position carries its chunk index and
that chunk's own end offset, so a boundary decides only how often the cursor
crosses one — and nothing else about ingestion moves: the first NUL byte still
ends the input (no valid packed byte is zero), and reading past the pad is still
`Unexpected end of stream`. Decoding rests on the same distinction: an encoded
integer lying wholly inside the current chunk is read from that chunk's slice in
one step, while a read that reaches the chunk's end stays on the byte cursor,
which is where end-of-stream is detected (`marshal.rs
(PackedDecode::read_integer)`).

(unlace) **The option-name contract.** Every `unlace` surface that takes
`--option NAME VALUE` checks the NAME in its own parser, before a binary is
opened or a `decomp_dbg` spawned
(`crates/unlace-cli/src/optname.rs (check)`), against the two tables the
engine dispatches on: the unlace stage-model options
(`crates/unlace-middle/src/p0_knowledge/options.rs (UNLACE_OPTION_NAMES)`)
and the upstream `OptionDatabase` element ids
(`crates/unlace-middle/src/p0_knowledge/options.rs
(UPSTREAM_OPTION_ELEMENTS)`). An unrecognized name exits 2 and names the nearest
catalogued spelling; nothing is decompiled. The check is up front rather than at
dispatch because the settable namespace is the control surface an agent reasons
with: a name that is silently ignored turns "flipping this decision changed
nothing" into evidence that the decision is innocent, when in fact it never
flipped. The subprocess surface could not learn it any other way — the console
reports an unknown name as an `Execution error:` on **stdout** while keeping the
session alive and exiting 0, and the driver deliberately does not treat a console
diagnostic as a verdict (§0.2), so the rejection had nowhere to surface.

(unlace) **The option-value contract.** The VALUE is the engine's to judge — each
option owns its grammar (`on`/`off`, a closed word set, a count, a prototype
model name) and only `Architecture::set_unlace_option` and `OptionDatabase::set`
know it — so, unlike the NAME, it cannot be checked in the parser. The in-process
surfaces get the refusal as a `Result` and stop
(`crates/unlace-cli/src/decompile_all.rs (apply_one_option)`), while the
subprocess surface has only the transcript: the console reports the refusal as an
`Execution error:` and, because the driver's script arrives on **stdin** rather
than as a pushed script — `errorisdone` is set only by
`crates/unlace-console/src/interface.rs (push_script_state)` — the
session simply runs on. The run then printed the DEFAULT C and exited 0, which is
the same false evidence the name check exists to prevent, and worse for being
indistinguishable from a decision point that genuinely changes nothing. So
`decompile.rs (option_failure)` attributes a diagnostic to the `option` echo
above it exactly as the analysis-commit arm does, and answers with
`option <name>: <reason>` and exit 1 — the wording and the status
`apply_one_option` already uses. This is a narrow exception to §0.2's rule that a
console diagnostic is not a verdict, and it stays narrow by attribution: only a
diagnostic whose own command was an `option` line is one, and the arm sits behind
the architecture arm, since a failed `load file` makes every later `option`
answer `No load image present` — a consequence, not a bad value. A value the
engine accepts, including one upstream's own lenient parsers tolerate, is
untouched; so is a two-parameter form such as `--option togglerule "subright
off"`, which reaches the console as the three tokens it wants.

(unlace) **Surfacing a failed function.** A per-function pipeline abort is
*recoverable*: the drive catches the unwind and returns the reason as an error
(`crates/unlace-decomp/src/infra/decompile_drive.rs (panic_message)`
recovers the panic payload's text — it must take the `catch_unwind` payload by
value, since a `&Box<dyn Any + Send>` downcasts as the box and loses the
message). Each front-end then decides how to report it, and every one of them
must make the failure observable:

- `decomp_all` / wasm record it as the function's
  `error` field and continue the batch (above).
- The console keeps the session alive — it prints `Skipping <fn>: <reason>` and
  returns success, so a datatest's `<stringmatch>` rules still evaluate rather
  than the whole file erroring
  (`crates/unlace-console/src/ifacedecomp.rs`, the `IfcDecompile`
  error arm). Because the *previous*, un-decompiled `Funcdata` survives, a
  following `print C` renders a shell with no structured blocks; the arm
  therefore stamps the reason onto that `Funcdata`
  (`crates/unlace-middle/src/substrate/funcdata.rs
  (Funcdata::set_unlace_pipeline_failure)`) so the emitted comment names the
  abort instead of blaming structuring (chapter
  [09](09-emission.md) §9.2).
- `unlace decompile` recognizes that notice in the subprocess transcript
  (`crates/unlace-cli/src/decompile.rs (find_pipeline_failure)`) and
  reports it: the reason plus the forwarded `decomp_dbg` stderr on its own
  stderr, and **exit 1** — the shell still goes to stdout. Without this the
  command exits 0 with a plausible-looking empty function, because the rendered
  shell is not empty (DIV-45; the contract is `docs/cli.md`).

(unlace) **The stdout boundary.** Every CLI command renders its output and hands it
to `crates/unlace-cli/src/output.rs (emit)` rather than calling
`println!`, which panics — exit 101, with a Rust panic trace on stderr — as soon
as a downstream reader closes the pipe, because Rust `SIG_IGN`s SIGPIPE and the
print macros unwrap the resulting `EPIPE`. A closed pipe is a normal terminal
condition, so the boundary is fallible and the failure is folded into the status
the command already reached (`output.rs (status_after)`): `BrokenPipe` keeps that
status and says nothing, any other write error is reported and forces 1.

Keeping the status is the load-bearing half. The write failed because nobody was
reading, which is orthogonal to whether the work succeeded, and stderr is still
open — so collapsing it to 0 would convert a false red into a false green:
`unlace catalog --check | head` would report a stale catalog as current, and the DIV-45
contract above would hold only while someone was listening. `unlace specs` is the
one command whose stdout is a child's (`slacomp`): it streams that pipe through
the same boundary and leaves stderr inherited, because slacomp's diagnostics are
on stderr while the `Compiling <spec>:` line that attributes them is on stdout,
and capturing both would print every warning of a run ahead of every progress
line (DIV-89).

(unlace) **The parity gates.** The datatest and stage corpora are plain cargo tests
(`crates/unlace-harness/tests/parity.rs`): each corpus runs in-process through the harness's
datatest runner, every `*.xml` directly in the corpus directory, from the repository root.
The passing assertions become `data:<name>` keys (a repeated name's Nth occurrence is
`data:<name> @dupN`) and are compared with the baseline's `data:` keys. A baseline key that no
longer passes, any failing assertion and any test file that cannot be parsed or run fail
the gate; a passing key absent from the baseline is reported and does not. A baseline
without a string-array `passing` is an error, never an empty baseline. `UNLACE_BLESS=1`
re-records the baseline from a run with no failures, keeping the file's other keys.

Script construction borrows the parsed single-function request. The subprocess
driver supplies its resolved binary path, effective address mode, output paths
and per-attempt defaults separately; retries and transcript diagnostics remain
in that driver. The script module owns command ordering and path quoting. Raw
and object-image loads retain their distinct spellings, explicit options follow
injected defaults, and each assertion keeps its existing application slot.

(unlace) **The console's filename grammar.** `unlace decompile` is the one front-end
that reaches the engine through a console *script* rather than an in-process
call: it writes `load file <path>` / `openfile write <path>` into `decomp_dbg`'s
stdin (`crates/unlace-cli/src/decompile/script.rs (build_script_for_input)`), where the
other three read the image with `bootstrap_from_object` and never tokenize the
path at all. Upstream reads every path with `s >> filename`, a pure whitespace
scan, so a path containing a space arrived as two arguments: `load file` took the
head as a BFD target and loaded the tail, and `openfile write` truncated the
redirect at the split, writing the C to a file named after the first component.
The four commands that take a path — `load file`, `openfile write`, `openfile
append`, `parse file` — now read it with
`crates/unlace-console/src/interface.rs (CommandStream::read_filename)`,
which accepts an optional double-quoted argument (`\"` and `\\` are escapes
inside quotes; any other backslash is literal, so a Windows path survives either
spelling) and is byte-identical to `read_token` for unquoted input, so the
vendored corpus and every script written before quoting existed parse exactly as
before. The two producers — `decompile/script.rs (console_path)` and its mirror in
`scripts/decompile.py` — quote only a path that needs it, which keeps the emitted
script byte-identical for every path that works today, including for an older
`decomp_dbg` reached through `--decomp-dbg` (DIV-100). The `rewrite rules`
command of `--rules FILE` (chapter 3, §3.2) reads its path the same way, and its
lines come directly after the load, ahead of every `option` line.

The redirect's own write is fallible for the same reason. `decomp_dbg` re-syncs
the open redirect after every command
(`crates/unlace-console/src/bin/decomp_dbg.rs (sync_redirect_file)`),
and the open both creates and TRUNCATES its target, so discarding the error is
how a mis-parsed path became silent data loss. A target that cannot be opened or
written is now reported on stderr, once per target — the CLI forwards that into
its failure report, so a write that did not happen is never mistaken for a
decompiler that produced nothing.

(unlace) **One decompile step, two surfaces.** Every front-end turns a function
into a `Funcdata` through the same driver-tier step
(`crates/unlace-console/src/decompile_step.rs (decompile_one)`), which
wraps the engine drive
(`crates/unlace-decomp/src/infra/decompile_drive.rs
(decompile_func_full_with_override_dyn)`) in the parts of the per-function
contract that are policy rather than pipeline. Today that is format-string
varargs typing (chapter [01](01-program-prep.md) §1.4), in two parts. The
shipped default (`formatstring static`) is a park-and-consume: the step hands
the FIRST drive the per-call-site prototype overrides the load-time resolver
already parked for this function on the architecture, which costs nothing beyond
installing them — but it means a function that has one may not adopt IR followed
before the park, because a prototype override is consumed at flow time. The
step then checks each parked override against that first drive, and withdraws
any the drive contradicts: a call that passes a different number of arguments
than the override declares, or a format argument that is not the resolved
string. The function is then driven once more without those overrides. Under
`formatstring full` the step also runs the loop the option began as: decompile
once, read the constant format strings off the lifted printf/scanf-family
`CALL`s, install the derived overrides and decompile a second time. Reading a
constant that way needs read-only propagation, so the step enables it for the
duration of the loop and restores the prior value. The caller supplies only the facts it has — the console its `map addr` /
`parse line` / `override` state, the whole-binary loop the function's DWARF
locals and the no-return flow prunes — through one seed struct, and both the
console `decompile` command
(`crates/unlace-console/src/ifacedecomp.rs`, `IfcDecompile`) and the
whole-binary loop
(`crates/unlace-console/src/project.rs (decompile_targets)`, behind
`decomp_all` / wasm) go through it. Duplicating the
step is a defect, not a variation: while the loop lived only in the console
command, `--option formatstring on` was a **silent no-op** on every whole-binary
surface even though `--mode aggressive` — and therefore `auto` under 500 KiB —
named it, so every benchmark number was measured on the weaker of the two. Making
both surfaces honour it then exposed what it costs: a caller whose call sites
yield an override is decompiled **twice**, which is +43% to +77% on a
printf-heavy whole binary (DIV-66). That cost is the reason the typing now
happens at load instead, and the reason `full` — the loop — remains a per-run
opt-in rather than the default.

The step's last drive checks raw caller reads (`callerreads.rs`,
chapter [04](04-calls-and-prototypes.md)): when the finished function returns
`void` and a direct caller reads one of its return registers after the call, the
step forces that return and drives the function once more, keeping the redo only
when it returns a value. Only the callee-first driver with a built call graph
delegates this question to its return settling pass. A batch that visits its
selection in ordinary order uses the same raw caller evidence as a single
function, even when the caller is outside the selection.

(unlace) **Surface defaults.** The drivers inject their defaults before the option
pass, from one shared table
(`crates/unlace-cli/src/decompile_all.rs (driver_default_options)`), and
which bundle a surface takes is named at its one call site rather than inferred: `option listing on` (DIV-15 — without the Listing the
default-on no-return propagation is a structural no-op, and a stripped binary's
unnamed exit wrapper swallows every following function into its caller), and
`option funcstart_patterns on` plus `option aif on` for non-x86-64 objects only
(DIV-20 — the prologue-pattern pass and the aggressive gap-walk are the primary
discovery sources where the x86-64 scan oracle does not apply).

The discovery bundle belongs to every surface, `unlace functions` included
(DIV-68). Discovery passes exist to add entries, so an inventory command that
declined them reported an entry set the whole-binary command contradicted —
`decomp_all` decompiled functions `functions` did not list. Because both
non-x86-64 passes read the Listing's code units and are inert without it, the
Listing is part of that bundle and not separable from it. The Listing-only
default remains the decompiling surfaces': on x86-64 it is measured entry-neutral,
so building it for enumeration would buy nothing and cost a whole-program decode.
Every injection yields to an explicit caller option — the driver skips it whenever
the caller (or the resolved preset) names that option at all — and none of them
touches the engine default or the console/datatest surfaces.

Single-function `unlace decompile` reads the same table, and that is why the table
is shared rather than duplicated: it builds a `decomp_dbg` script instead of
loading in-process, so it applies the pairs as `option` lines ahead of
`read symbols` (`crates/unlace-cli/src/decompile/script.rs (build_script_for_input)`).
What it does differently is *when*. It injects the Listing up front and holds the
discovery half back for a **second attempt**, made only when the console answers
a by-name selection with `no function matches`.

The gap that forced this: on a non-x86-64 image `unlace functions` listed, and
`unlace decomp_all` decompiled, entries that exist only because
`funcstart_patterns` found them, while `unlace decompile <that generated name>`
answered that no such function exists. unlace printed a name it would not then
accept, which is worse than not finding the function at all — an agent cannot
tell a name it mistyped from a name the tool minted. It hid behind the mode
policy, since `auto` resolves to `aggressive` under 500 KiB and that preset names
all three options itself, so it surfaced only above the size threshold or under
an explicit `--mode reliable`.

The retry rather than plain alignment, because the bundle is not free. It changes
the ENTRY SET, and not every entry it adds is real: on i386 and PPC64 the
prologue matcher seeds a start a few bytes inside a function it already knew
(PPC64 ELFv2's local entry point sits 8 bytes past the global one), and
`funcboundflow` truncates the outer function's flow at that seed, so a
`__do_global_ctors_aux` that decompiles to a loop becomes an empty husk. A
whole-binary surface takes that trade knowingly — its inventory has to contain
everything it will decompile, and the husk is a discovery defect to fix at the
analyzer tier, not a reason to under-enumerate. A caller who has already named
one function gains nothing from the wider inventory unless the name is not there,
which is exactly the condition the retry tests. So the first attempt is the
script this surface has always emitted, and only a MISS — not an ambiguity, not a
load failure, not a pipeline abort, and never an `--addr` selector — buys the
second one.

(unlace) **The watchdog.** `decomp_all --max-fn-seconds N` (`0` disables) is
driver policy, not a phase-model option. An unfiltered whole-binary run in the
resolved `fast` preset defaults to 10 seconds per function. Native selected
runs and other presets retain 120 seconds, and an explicit value always wins.
The WASM front-end arms the same 10-second budget only for fast whole-binary
`decompile` and `project` commands; its other commands remain unbudgeted. The
driver sets the budget on the
architecture (`crates/unlace-cli/src/decompile_all.rs
(decompile_all)`), which the drive arms as a wall-clock deadline covering
flow-follow, the jump-table sub-pipeline, and the action pipeline
(`crates/unlace-decomp/src/infra/decompile_drive.rs
(decompile_func_full_with_override_dyn)`). The deadline is probed cooperatively —
at every group/sub-action boundary and repeat gate
(`crates/unlace-middle/src/infra/action.rs (ActionGroup::apply,
Action::perform, ActionRestartGroup::apply)`), every 1024 op-visits inside the
rule-pool loop (`crates/unlace-middle/src/infra/action.rs
(POOL_DEADLINE_STRIDE)`), at the heritage loop
(`crates/unlace-middle/src/p3_dataflow/heritage.rs`), before each
range heritage's guard placement visits and before each
address the written-slot guard guards, every 256 new values a pointer walk of
`stackstoreguard` visits, every 64 steps of a variable-merging pass
(`crates/unlace-middle/src/p6_variables/merge.rs (Merge::budget)`,
chapter 06), every 1024 seeds the implied-variable walk visits
(`crates/unlace-bandb/src/p6_variables/coreaction_cleanup.rs
(MARK_IMPLIED_PROBE_STRIDE)`), every 256 Varnodes the dead-code sweep visits
(`crates/unlace-emit/src/p9_emit/coreaction_render.rs
(SWEEP_DEADLINE_STRIDE)`: destroying a dead operation unlinks it from each
input's reader list, which is linear in that list, so a function whose dead
operations all read one Varnode sweeps in quadratic time and the sweep stops
where the budget ends, leaving the rest of the dead operations in place),
before each region attempt of region identification (chapter
07), before each call-argument trial `ActionActiveParam` scores and every 256
steps of the trial's use walks (chapter 04), and again after the final layout checks: the drive
publishes its deadline to
`crates/unlace-middle/src/substrate/budget.rs (deadline_passed)`,
so a walk inside one pass gives up rather than run past it. Flow-time
jump-table recovery probes it too, before and after each table's attempt and
after its basic and default-path models (`crates/unlace-lift/src/p2_lift/flow.rs
(FlowInfo::recover_jump_tables)`, `crates/unlace-middle/src/p2_lift/jumptable.rs
(JumpTable::recover_model)`); a table reached past the deadline is not attempted
and its indirect jump is truncated as an unrecovered one. Inside a model, every
loop over the values of the switch variable (building the address table,
checking its rows against the guards, labelling them) advances through
`crates/unlace-middle/src/p2_lift/jumptable.rs (walk_within_budget)`,
which fails the walk once a probe sees the budget spent, so a table of any
length the `jumptablemax` ceiling admits ends with its drive instead of after
its last row. On expiry the
containers stop scheduling work and unwind; the driver converts that into the
function's `error` record (a pass panic after the deadline passed reports the
same budget error) and the batch continues. The record names where the budget
ran out: the first probe to see the expiry records its site
(`crates/unlace-middle/src/substrate/budget.rs (note_budget_site)`)
and later ones leave it, so the site is the innermost polled loop that was
running when the deadline passed — an action (a rule pool adds the rule that
applied most since the function's reset, `crates/unlace-middle/src/infra/action.rs
(ActionPool::budget_site)`, or the two rules that undo each other on one op,
`action.rs (ActionPool::rewind_site)`, chapter 3, §3.2), heritage,
variable merging, region identification,
region structuring, `action activeparam`'s trial scoring, a
store-reachability walk or a jump-table step (`jump-table value walk` for
the loop over a table's values). A walk that recurses too often
to read the clock at each step probes through
`budget.rs (budget_probe)`, which reads it every 256th call and,
once it has seen the budget spent, answers at once for the rest of the drive;
it names no site, so the loop driving the walk names it. While a flow-time table is being recovered
(`budget.rs (JumpTableScope)`) a site from inside that recovery — an
action of the reduced `jumptable` pipeline, say — is suffixed with the indirect
jump's address. Each drive starts with no site and restores the enclosing
drive's on exit. A memory-limit trip keeps its unsuffixed message. `unlace
decompile` passes the same budget to `decomp_dbg` (`--max-fn-seconds N`,
default 120 like its `--json` face, `0` none), which sets it process-wide
(`decompile_drive.rs (set_default_fn_budget_secs)`) for every drive whose
architecture carries none. The flow `load function` / `load addr` follow before
any drive, which the next `decompile` adopts, is held to the same budget and
memory limit (`decompile_drive.rs (build_and_follow_flow_within_budget)`): a
follow still running when either runs out fails the load with that one's
error, whose site is `flow following` unless a probe inside the follow (a
jump-table step) named one, which `unlace decompile` reports as the function's failure, so a
truncated IR is never adopted, and the drive that adopts a completed one arms
its own, measuring from where the follow left the resident set. Its clock is
charged for the follow: the IR carries how long the follow took
(`crates/unlace-middle/src/substrate/funcdata.rs (Funcdata::flow_spent)`)
and the adopting drive's deadline is that much nearer, so `unlace decompile`'s
budget bounds the follow and the analysis together, as a `decomp_all`
drive's does. A `decompile` that rebuilds the flow instead (a console fact
between the two commands, `formatstring full`) follows it again inside its
own drive and is not charged for the load's follow. When the adopting drive
stops at its budget or memory limit,
the console keeps for `print C`'s failure shell a function it builds without
following the flow again (`decompile_drive.rs (budget_stop_shell)`): that
follow, every jump-table recovery included, would run past the limit that
stopped the drive, and the shell prints nothing it adds. A later command that
reads the IR — `print raw` and the `region` commands, which `unlace decompile
--raw` / `--regions` run — follows it then, unbudgeted, so it prints the raw
p-code and regions it printed when the stop followed again at once
(`crates/unlace-console/src/ifacedecomp.rs
(IfaceDecompData::follow_stopped_flow)`). The follow
recovers every jump table, and a jump table's sub-pipeline heritages
everything flow has reached, so in a huge function the follow is where the
memory goes.
`--max-fn-memory MiB` arms the
same probes with a memory limit
(`crates/unlace-middle/src/substrate/fnmemory.rs`): the driver sets
it process-wide, each drive reads the resident set it starts from (first
releasing free heap pages with glibc `malloc_trim` and reading again when the
process holds 16 MiB more than the last release left,
`fnmemory.rs (settle)`), and
`crates/unlace-middle/src/substrate/budget.rs (budget_spent)` —
the one test every probe makes — also asks, reading the resident set at most
every 50 ms, whether the process is over the limit and the drive itself has
added at least 64 MiB (`fnmemory.rs (trips)`), so what the batch built
up before a function began cannot stop it. What a function leaves behind for
the rest of the run should be its result and the facts later functions read,
not its working state: a `Funcdata` releases on drop the fspec-space entries
its call specs registered under their process-unique handles
(`crates/unlace-middle/src/substrate/funcdata.rs (Funcdata::drop)`),
which were otherwise kept for every call site of every function; an inlined
callee's handles pass to the function it is inlined into, whose cloned call
ops still name them
(`crates/unlace-lift/src/p2_lift/flow.rs (FlowInfo::inline_flow)`), and the
per-callee summaries a run caches are stored compactly (04, `calleedeadarg.rs`).
The allocator keeps a function's freed working memory resident, so without
a release a batch would start every later function at the high-water of the
largest one before it, and the pages a function cannot reuse would count as
its growth. With no explicit limit (the cgroup default, or none) the drive
start releases them once the process holds 64 MiB more than the last release
left, at most one part in 32 of the time since the last release
(`fnmemory.rs (release_due)`), which also returns them to the rest of
the machine. A rule object outlives the function it ran on, so
`RuleMultiCollapse` cuts its witness table back at each reset (03). The
callee-first driver holds every result until its last round has run: it
writes each one, in a `--jobs` worker's result record, to an anonymous
temporary file and reads it back when a round or the final document needs it
(`crates/unlace-cli/src/decompile_all/result_store.rs (ResultStore)`),
falling back to the encoded record in memory when the file cannot be made or
written; after a failed write the file is only read, so the records already
on it stay readable.
It also drops the call graph, and with it the reference index, before its
first decompile and returns the freed pages: only the plan and the callback
park read the graph, and the park's answers about the targets are taken up
front (`crates/unlace-cli/src/callgraph.rs (CallGraph::callback_refs)`).
On serde-hkx's `hkxc.exe` that is 242 of the 312 MiB of heap the first
function started with, leaving about what a `--jobs` worker starts with.
The `decomp_all --json` document is written to stdout a record at a time
(`crates/unlace-cli/src/decompile_all.rs (write_selected_json)`), so
neither it nor the value tree it is rendered from is held whole beside the
results; built whole, the two took about four times the document's size at
the end of the run. The release at a drive's start uses glibc's `malloc_trim`
and happens only on Linux with glibc; elsewhere the drive starts from the
resident set the allocator left.
A drive armed only by the limit
gets a deadline a year out so the probes run. The trip holds for the rest of
the drive, the function's `error` names the limit, and the drive releases free
heap pages on the way out. Without the flag, a process under a finite cgroup
v2 `memory.max` takes the cgroup default instead
(`fnmemory.rs (use_cgroup_default)`): the serial run, every `--jobs`
worker (the parent passes a value only when one was given) and `decomp_dbg`
(`--max-fn-memory cgroup`). It budgets the container, not the process. With
a margin of max(512 MiB, 10% of the cap), a drive trips once some capped
cgroup on the path to the root holds more than its cap less the margin,
counting `memory.current` without the file-backed LRU pages reclaim can drop
(`crates/unlace-middle/src/substrate/hostmem.rs
(unreclaimable_bytes)`), AND the drive has itself grown by that cgroup's
floor: the margin, or half the room the cap left the process when the drive
started if that is less, and never under 64 MiB (`fnmemory.rs
(cgroup_trips)`). The room term is what keeps a runaway under a small cap
from reaching the cap before the floor. The cgroup files are read only on a
sample that finds the drive grown that much. A fixed per-process share of
the cap would stop functions the container could have held while the other
workers were small; the shared
budget stops only a function that has grown by the floor while the container
is inside its margin. Inside that band the stop is a judgment: a function
that grew by the floor while other workers filled the container can be
stopped although it would have fit, and which one it is varies from run to
run, but each such stop usually replaces a worker the kernel would have
killed outright. A run outside a capped cgroup has no default. The resident set
is `hostmem.rs (resident_bytes)`: `VmRSS` on Linux, and on Windows the
larger of the working set and the private commit; a platform that reports no
resident set (macOS) refuses a non-zero limit. Printing the function counts
against the same budget: the drive hands back what is left of its deadline
with the function (`crates/unlace-middle/src/substrate/funcdata.rs
(Funcdata::render_budget)`), and whoever renders it publishes that, counted
from when rendering starts, as the deadline the probes read
(`decompile_drive.rs (RenderBudget)`): the batch render and its variable
extraction (`crates/unlace-console/src/project.rs (decompile_pulled)`)
and the console's `print C`. The printer probes before each statement of a
basic block and every 256 Varnodes of its local declarations
(`crates/unlace-emit/src/p9_emit/printc/
(PrintC::emit_basic_block_ops, PrintC::emit_local_var_decls)`) and stops
printing once it has passed; the batch probes again after the C text and
after the variable extraction. A render past the budget never reaches the
output: the function's `error` (or the console command's error, which
`unlace decompile` reports as `decompilation failed for <fn> in <binary>:`
followed by it) is the budget message naming `rendering C` or `extracting
variables`. A function
whose drive and rendering complete before expiry is byte-identical with or
without a budget, and the console/parity paths set one only through
`decomp_dbg --max-fn-seconds`. It is not a hard wall around discovery,
unprobed SLEIGH work, assembly/JSON construction, total project time, or
memory.

(unlace) **Where a large function's time goes.** The budget can run out in
any phase it covers: following flow (jump-table recovery included), the action
pipeline, a restart that follows flow again, or rendering. The main loop
repeats until a whole pass changes nothing, and each pass runs heritage,
dead-code removal, type propagation and the rule pools over the whole function;
each flow round that meets an indirect jump runs the
`jumptable` sub-pipeline over everything flow has reached. Two unlace
mechanisms repeat larger units: a function whose final layout spoils the stack
store guard is analyzed again from scratch without it (chapter 06), and each
region-structurer round tries every live loop head (chapter 08). So per-pass
work stays linear in the function where upstream's is. A pass that tests many
candidates against the same unchanged graph builds its index once for the
round or scan (`region_structurer.rs (RegionStructurer::components_by_addr)`,
`blockaction.rs (CollapseStructure::ifnoexit_deferred)`). A walk of one space's
Varnodes reads that space's run of the location set
(`crates/unlace-middle/src/substrate/varnode.rs (VarnodeBank::iter_loc_space)`)
instead of filtering every Varnode. A walk over a block's leading operations
follows the block's operation links instead of collecting the block first
(`coreaction_render.rs (ActionMultiCse, ActionShadowVar)`). `ActionMultiCse`
reads the phis at the head of the block, passing over copies, and stops at the
first other operation. `ActionShadowVar` reads the phis among the operations
at the block's start address, passing over other operations, and stops at the
first operation with another address. A test that walks every operation runs after the cheap tests
that can already refuse (`fillrefine.rs (split_fill)`, chapter 03).

(unlace) **Synthesized structures across a batch.** With `structsynth` on, a
function decompiled later can measure more of a record that an earlier one has
already named. The layout ledger then mints the larger layout beside the older
one instead of widening it (chapter [05](05-types.md) §5.2, struct synthesis).
After an eager batch (`decompile_targets` behind `decomp_all`,
`decompile_export_targets` behind the browser front-end's project export),
`crates/unlace-console/src/project.rs (converge_synthesized_structs)`
asks the ledger which names have been superseded and decompiles again, once,
exactly the results that spell one. The default callee-first order
(`protoorder`, chapter [04](04-calls-and-prototypes.md)) runs the same sweep at
its end, in its own plan order
(`crates/unlace-cli/src/decompile_all/callee_first.rs (converge_callee_first)`),
and within a budget: a redo costs what the function's first decompile cost, so
the redos are admitted shortest first, charged the lines each first body
printed, up to 5% of what the whole first pass printed or 2,000 lines,
whichever is more
(`crates/unlace-cli/src/decompile_all/callee_first.rs (STRUCT_SWEEP_BUDGET_PCT)`),
and a body of at most 32 lines is always admitted. A function the budget does
not reach keeps its first body, whose superseded structure is still defined and
still answers for it. Every other binary measured redoes under 2,000 lines, so
the budget reaches only outliers: an AutoIt-compiled 1.2 MB image names
superseded `this` records in 37 bodies of about 1,500 lines, the interior
entries of one interpreter routine, and redoing them took a fifth of its run.

(unlace) **A result read from a `void` function.** After each function of the
callee-first plan, the driver decompiles again every function recovered `void`
whose result a caller reads
(`crates/unlace-cli/src/decompile_all/callee_first.rs (VoidReads::settle)`), each
told the storage its callers read, in plan order, together with each reader of
a function whose recovered return a redo changed, each function whose float
return a reader keeps as another type, and each redone function left returning
a register a call only clobbers, for up to ten rounds, since a redone
wrapper reads its own callee's result. The recording hook is the one
that states `callrettype`'s return
(`crates/unlace-console/src/project.rs (decompile_pulled)`), and the
recovery is chapter [04](04-calls-and-prototypes.md)'s. A redo that fails keeps
the first body. The worker pool, which has no callee-first order, does not run
it.

(unlace) Which `struct_N` a layout becomes is decided by the order the program is
visited in, so the whole-program surfaces that keep a ledger take the SAME
order. The browser front-end's `project` export calls the eager batch directly (`crates/unlace-wasm/src/lib.rs`) and keeps the eager schedule, since the plan is a `unlace-cli` driver. If a redo fails where the first pass
succeeded, for example because it ran past a watchdog budget that the first pass
fit in, the first body is kept. That body still names a structure that is
defined. The header declares only what
the document names. `build_header` passes the type block through
`prune_unreferenced_synth_types`, which keeps a synthesized `struct_<digits>`
definition only when a prototype, a body, an exported variable row or a field of
another kept definition names it.

(unlace) **The worker pool.** The per-function loop is ~96% of a whole-binary run's
wall clock, and the engine is structurally single-threaded: a `Funcdata` holds
`Rc<ArchContext>` and the flow environment a raw `*const Architecture`, so nothing
in the pipeline is `Send`. `--jobs N` on `decomp_all` and
`decompile-graph` therefore fans the loop out over **processes**, re-executing the
`unlace` binary itself (`crates/unlace-cli/src/jobs.rs`) in a hidden worker
mode. `--jobs 1` is the default and is the in-process loop above, unchanged; the
console and parity paths never see a pool.

The record codec is isolated in `crates/unlace-cli/src/jobs/wire.rs`;
it does not own worker processes or scheduling. Chunk specifications keep their
version marker. A result frame is version 14: it carries the token map (`--tokens`)
and the C syntax tree (`--ctree`) of each record when the parent asked for them, so
those flags give the same document at every job count. Fields are little-endian and
in a fixed order. A worker flushes each completed function's result, and the parent keeps
every complete frame before a truncated tail. Wire counts reserve no more
storage than the remaining bytes can justify. Literal-byte tests pin both
formats independently of their decoders.

Worker-result reconciliation indexes produced records by byte address and
then walks the requested targets in order. The last produced record for an
address wins, and each stored record is consumed once; missing records become
errors without moving neighboring results. Lookup-table iteration cannot
determine output order.

Scratch storage is owned by `crates/unlace-cli/src/jobs/scratch.rs`.
The session holds a temporary-directory guard through inventory, worker and
result handling, so normal return, errors and unwinding all release its files.
Directory creation is exclusive and requests private Unix permissions before
any content is written; the final mode remains 0700 regardless of umask. Missing
temporary parents are still created. The pool holds an exclusive `owner.lock`
file lock until its guard drops. That marker is published by renaming an already
locked temporary file, so a concurrent sweep cannot mistake an owner still being
initialized for an abandoned run. A sweep removes only versioned directories
whose published owner marker it can lock without waiting; an inaccessible marker
or lock error leaves the directory intact. Process IDs and ages do not prove
abandonment across PID namespaces sharing the same temporary directory. When
the temporary filesystem cannot lock files, the pool runs without a marker, so
its directory is never a sweep candidate.

Names use `unlace-jobs-v2-<pid>-<suffix>` so older PID-based sweepers do not recognize
them as cleanup candidates. The PID remains diagnostic. Legacy and unmarked
directories are left alone because their ownership cannot be proved. Normal guard
cleanup and the workers' parent-pipe cleanup still release their own directories.

Synthesized-structure reconciliation is owned by
`crates/unlace-cli/src/jobs/synth.rs`. It keeps the first-pass and sweep
caches, replay plans, compatible renames and serial fallback together. The pool
hands it the recorded run and receives the final worker kind and optional table;
worker lifetime, chunk scheduling and record serialization remain separate.

The pool is driver policy, and its contract is that it cannot be observed in the
output. Work is planned longest-first into equal-work chunks and handed out
dynamically, which is deliberately not output order; every target owns a slot
index and results are filed positionally, so the merged document is identical to
`--jobs 1` whatever order the workers finish in. On `decomp_all` that is
`--jobs 1 --option protoorder off`: the serial default decompiles callees first
(chapter [04](04-calls-and-prototypes.md)) and a worker cannot see another
worker's callees, so a pool never takes that order and says so on stderr before
it starts. `decompile-graph` does not take it, so there the serial run is the plain one. What the pool cannot make
identical is the emission the engine already makes depend on decompile history:
a handful of type and symbol decisions are first-toucher-wins inside one
process's database, so they follow the SET of functions that process decompiled,
and sharding changes that set. Measured at 2 records in 32,777 on an 18 MB PE,
both a two-byte string constant rendering as `"BM"` rather than the UTF-16
`"䵂"`; narrowing a serial run to one of those functions flips it the same way,
so the dependence is the engine's and not the pool's.

The synthesized structures of `structsynth` are the same kind of state at a
larger scale, and the pool reproduces it instead of living with it. The serial
run names each `struct_N` in decompile order, every ledger lookup reading what
the functions before it minted, and then decompiles once more the functions that
name a structure a later, larger one superseded. A worker left to itself would
number its own structures. What a function ASKS the ledger, though, does not
depend on what it is answered: the evidence is collected before anything is
installed, and a field takes the type an access carried. So the first pool's
workers record every lookup and what their own ledger answered
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(SynthRequest)`), and the parent, which decompiles nothing, replays the lookups
in target order through the ledger's own decision
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(Replay)`). The replay yields every answer, every mint, the superseded set and
the answers the convergence sweep's lookups will get.

Most functions need nothing more. A function whose own worker answered each
lookup with a structure that has exactly the members of the serial answer's --
it minted what it measured, and so did the serial run under another number --
printed the serial text with other numbers, so the parent renames the
identifiers in its C, prototype, variable types and type definitions
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(renaming)`). The renaming is refused when an answer's members differ, when two
names would become one, or when the text spells a structure name the renaming
does not cover or spells one inside a string or character literal
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(rename_identifiers)`), and when a name it covers is a symbol's rather than a
type's -- nothing unlace names spells a `struct_N`, but a binary's own symbols
could. On `tar` O2, 100 of the 106 functions that synthesize
are renamed. The rest are decompiled a second time by the same workers, each of
which first destroys the structures it minted itself, and every type built on
one (`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(forget_minted)`), mints the replayed structures in the serial order
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(install_table)`) and answers each lookup with its replayed name; a function the
sweep will decide differently is renamed onto its sweep answers or goes out
twice in that pool, and the parent applies the sweep on the first-pass text
exactly as the serial batch does (`crates/unlace-cli/src/jobs/synth.rs (name_structs_serially)`). The second
decompile records its lookups as well, and they have to be the first ones,
repeats aside. A decompile can ask one question twice (a restarted pass measures
the same layout again), whether it does follows the process's history, and a
forced worker answers a repeat as it answered the first asking
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(distinct)`), so the replay also requires every question to get the same answer
at the end of its function as when it was first asked. A function whose first
answers do change what it asks next is the real exception: its questions up to
the first difference were answered as the serial run answers them, so the parent
takes the corrected record, replays again and renames or decompiles only the
functions whose answers moved.

Replay cache checks borrow the answer names and current definitions instead of
constructing temporary owned keys. A match requires equal answer count, absent
answer positions, names and full definitions; a held name with no minted
definition differs from a newly minted name. Owned keys remain attached to
retained results across replay rounds. Each retained first-pass result also
owns its rename provenance, so replacement and invalidation update the result
and its reported rename count together. The cache stays sparse over functions
that asked the ledger; sweep results remain separate from first-pass results.
Each plan owns its temporary replay. After deriving the answers, superseded
names and ordered worker message, the plan consumes the replay's minted table
into its name lookup instead of copying names and field recipes. Replay rounds
still start from a fresh clone of the same base ledger.

A structure can travel only if another process can rebuild every field type,
and a named type counts only if the worker's load created it
(`crates/unlace-bandb-core/src/p5_types/structsynth/shard.rs
(AtLoad)`): `pebnames` creates `PEB` and `TEB` the first time a function reads
them, so one worker holds them and another does not. The unnamed unknown
placeholder a Varnode starts with is held by no factory and is rebuilt as itself
(chapter [05](05-types.md)). When such a field would
have to travel, when the questions do not settle in four rounds, when a repeated
question could be answered differently, or when a second decompile fails where
the first did not (a dead worker, a table it could not install), the functions
that asked are decompiled again in target order by one worker that runs the
ledger and the sweep itself, which is the serial computation restricted to the
only functions that take part in it, and stderr says so. Only a function the
watchdog or a worker failure cut short in the first pool is exempt from the
checks, since it asks a different number of questions on every run.


Across thirty-two binaries (seventeen projects at O0, O2 and
O2-noinline, stripped and with DWARF, an ARM firmware ELF and two PEs) at
`--jobs 2` and `--jobs 4`, `decomp_all` (text and `--json`) and `decompile-graph` are byte-identical to the serial run, with 788 of the 852 functions that synthesize renamed at
`--jobs 4`, 93 decompiled again and none sent to the one-worker path; a third
pass that forces every one of them to decompile again lands on the same
documents. (On `decomp_all` the serial side of that comparison is
`--option protoorder off`, above.) What a pool cannot repair is a header type
it never touches: `dash` with DWARF still places one debug-info structure in
one of two spots from one serial run to the next, since the type tree orders it
by an address. The parent resolves the concrete
`--mode`, every `--option` and the watchdog budget once and passes them to every
worker, so a shard cannot resolve a different policy just because the run was
sharded. `--assert` and `--raw-image` are refused with a pool: assertion outcomes
are per-load state a merge cannot reconstruct, and a raw image's entry seeds are
its load.

A worker's load is the expensive half of it — 17 s and 469 MB on an 18 MB PE, next
to ~70 ms for the average function — so a worker is started once and then serves
chunk after chunk down a pipe until the plan is empty, and is recycled only when
the functions it has decompiled reach a ceiling. That ceiling bounds an allocator
arena rather than a leak: per-function transients are freed, but a process keeps
their high-water mark, so only a fresh worker returns to the memory floor. A
worker also skips the whole-binary discovery the parent has already run
(`fast_funcdisc`), because that discovery is most of the load; its *product* is
what `FlowInfo::queryCall` reads, so the parent hands its canonical inventory
over instead, replayed through the loader-symbol seam
(`crates/unlace-console/src/engine.rs (ConsoleProgram::seed_function_inventory)`).
The seeding is strictly additive — an address this load already resolves, or a name
it already carries, is left alone — because a name is installed into the scope its
`::` path names, and replacing one buries a name the worker derived correctly.
The ARM frame recovery (`armframes`) is the other half of a stripped A32 load, and
its decisions shape more than the inventory: the final Listing it builds also
decides decode modes, no-return facts and call returns. The parent therefore writes
the recovery's outcome next to the inventory: the final frame roots, code-pointer
and AIF entries, and the prior entries it retained. A worker replays that record
and builds only the final Listing from it, which is the parent's Listing because
every discarded round ran in a rolled-back decode context
(`crates/unlace-cli/src/decompile_all.rs (replay_worker_arm_frames)`).
`--jobs-full-load` restores the parent's exact load in every worker.

The pool's width is fixed after the parent's load, the only point at which the
parent knows what a load costs (`crates/unlace-cli/src/jobs.rs
(affordable_jobs)`). A worker is priced at a quarter of the parent's peak
resident set, less what its decode lanes added (256 MiB at least; the whole
peak under `--jobs-full-load`), and the pool may take two thirds of the memory a
new process could still take
(`crates/unlace-middle/src/substrate/hostmem.rs (available)`). On
Linux that is `MemAvailable`, or the headroom of the cgroup v2 hierarchy the
process runs in when that is smaller: each cgroup on the path to the root with
a finite `memory.max` leaves that cap less its `memory.current` without the
file-backed LRU pages reclaim can drop, and the smallest such headroom bounds
the pool (`hostmem.rs (headroom_from)`), because a container's cap kills a
worker long before the host runs short. On Windows it is the smaller of the
free physical memory and the commit still available under the commit limit,
and the parent's cost is the larger of its peak working set and its peak
commit: Windows refuses an allocation past the commit limit rather than
overcommitting, and the worker aborts. On macOS it is the physical memory times
the percentage the memory status reports free, and the cost is `ru_maxrss`.
`--jobs auto` comes down to what fits and names the bound it hit; an explicit
`--jobs N` is kept and warned about. Where neither number is known, `auto` is
the core count.

Progress is written to stderr. Its ETA is withheld until each worker has completed
its first chunk and then uses only the rate measured after that point, so every
one-time worker load remains in elapsed time without being charged again to each
remaining function.

A pool is also the first arrangement that can enforce the watchdog for real. The
in-process deadline above is cooperative, so a function wedged where nothing probes
it runs straight through; the parent, which is not the stuck process, kills a
worker that has produced no record for well past the budget and records the
function it was running as `error`. The same budget is a wall clock, so a
function that finished just inside it serially can miss it under N-way contention;
the run counts those and says so, as it counts the functions lost to a worker that
died. Cancellation runs the other way: each worker's stdin is a pipe whose only
write end its parent holds, so end of pipe means the parent is gone by any route
including SIGKILL, and the worker removes the pool's scratch directory and exits
rather than running on reparented to init.

Progress is the result file growing, so a worker that holds its records back has
to show progress some other way. The one-worker structsynth path does: it
delivers its ordered chunk only after its own convergence sweep has run, and that
chunk is every function that synthesized (8,991 of dxcompiler.dll's 37,204). Its
silence used to look exactly like a wedged function. The parent killed the worker
after four budgets plus a load, blamed the chunk's first function (a 144-byte one
that decompiles in 2 ms), and re-ran the rest one function per chunk, which
undoes the ordering the path exists for. So that worker writes a begin frame as
it starts each function, in the pass and in the sweep. The frame carries the
function's chunk position and is not a record
(`crates/unlace-cli/src/jobs/wire.rs (ResultWriter::begin)`). The stall
window then measures one function, as it does for any streaming worker. If the
worker dies anyway, the last frame names the function it was on, and only that
function is the suspect.

A worker that dies — a panic no per-function guard catches, an OOM kill, a
signal, or that stall kill — costs the function it was running and nothing else.
A worker decompiles its chunk in spec order and flushes one record per function,
so the records it leaves are a prefix: the first target without one is the
function it was on, and every later target never started. The holding worker
leaves no records, so the function it was on is the one its last begin frame
names, and every other target counts as never started. Before it takes more
work, the thread that served the chunk re-runs each of those targets once as a
chunk of its own (`crates/unlace-cli/src/jobs.rs (retry_order)`): the
function that was running goes first, onto the fresh worker the thread starts
next, so the `error` record it ends with is what it does alone, and the targets
that never started follow. A worker that died before opening its chunk (the
result file it creates just before its first target is what tells) ran none of
it, and every target of the chunk is re-run the same way, whether it died
between chunks or in its own program load. A load death used to forfeit the
whole chunk unretried, on the theory that every re-run would repeat it, but the
parent has already completed that load on the same binary, and the deaths that
actually occur there are the machine's: a pool's memory peaks while its workers
load at once, and an allocation refused then aborts the worker, which Windows
reports as `0xc0000409` (the shape of issue #1039's report: 188 functions of a
17,837-function export lost to that exit code, each of which decompiled on its
own). A load that fails every
time is bounded by the pool-wide check below instead, as a re-run that could not
start counts against it. Two failures are not re-run, each because a re-run would
repeat a cost no single target caused or one already paid. A function the stall
watchdog killed has already run four times past its budget, and the in-process
watchdog's verdict on such a function is final too. And a chunk no worker ran,
because its spec could not be written or no worker could be spawned, failed for a
reason no target has. A re-run is never itself re-run. The cost is one extra worker load for every
function that fails again on its own, since its crash takes the re-run's worker
with it, and the stopping rules only cap that cost where re-running is futile.
Chunks are cut from a size-sorted order and functions that crash alike sit side
by side, so the targets that never started are re-run in bit-reversed order
(`crates/unlace-cli/src/jobs.rs (spread)`): every prefix of that order
samples the whole chunk, and a run of neighbouring crashers cannot look like a
chunk full of them (its weakest pattern is a crasher at every other place, since
the first half of the order is the even offsets). A function that stalls when
re-run costs one stall window and the chunk carries on, as a stall in a planned
chunk costs one function. A chunk stops re-running, and its remaining targets
keep their record with `; not re-run: <why>` appended, at the first re-run that
cannot reach its target (no worker spawns, or the fresh one dies before opening
its chunk), once two of its re-runs have stalled, which caps its extra stall
windows at two, or once eight of those targets have failed again and outnumber
the ones recovered (`crates/unlace-cli/src/jobs.rs (ChunkReruns)`); the
function that was running only counts toward the stalls, since it is expected to
crash again. And a pool-wide check (`crates/unlace-cli/src/jobs.rs
(RetryGate)`), asked each time a re-run would start, holds it back while sixteen
or more re-runs have failed or could not start and they outnumber every record
the workers
delivered, planned or re-run: workers that die on everything deliver nothing and
so pay a bounded number of extra loads, and since a held-back re-run cannot
fail, a run whose workers mostly work catches up and resumes re-running, even
after a burst of crashes among the large functions the planner runs first.
Re-runs stay on the thread whose worker died.
That keeps termination structural — a thread re-runs at most the targets of the
chunk it holds and never waits on another thread — and costs no parallelism,
because that chunk was that thread's serial work to begin with. Every target
still reaches the result sink exactly once, which the positional merge depends on, and the closing warning reports what the
re-runs recovered separately from what is still lost.

(unlace) **Declared function boundaries.** Every function boundary the engine knows
is derived: discovery supplies the entries, and the extent is the
address-contiguous clip `[entry, next_entry)` over an unbounded flow follow
(`crates/unlace-console/src/funcextent.rs`). That is the wrong answer on
exactly the images where reverse engineering is hard — obfuscated, packed or
hand-written code, where a missed entry merges two functions and an invented one
splits a body — so a caller can override both halves.

The primitive is a **declared extent**, entry VMA → byte size, held per program in
`crates/unlace-console/src/engine.rs (ConsoleProgram::declared_extents)`
and written by
`crates/unlace-console/src/engine.rs (ConsoleProgram::declare_function)`.
Declaring also installs the `FunctionSymbol` and the name→address registration
`map function` installs, so the entry enumerates, resolves by name and names its
call sites; an address that already carries a function symbol is renamed rather
than given a second one, and only when the caller supplied a name. The store is
consulted by every later load of that entry — `load function`, `load addr`
(`crates/unlace-console/src/ifacedecomp.rs`) and the whole-binary loop
(`crates/unlace-console/src/project.rs (decompile_targets)`) — which pass
it as the `Funcdata` size that bounds flow following (chapter
[02 §2.1](02-lift-and-flow.md)), and by `funcextent` when the inventory reports an
extent. A declaration therefore outlives the one command that made it, which is
what separates an interface from a one-shot flag. It also enters the whole-binary
target list whatever the image says about where code lives, because the entry-VMA
set `declare_function` writes
(`crates/unlace-console/src/engine.rs (ConsoleProgram::declared_entries)`)
is consulted by the section-flag filter above.

(unlace) The same lying flags reach the **run verdict**. A run that discovered
nothing is a failure only when the image carries executable content — a data-only
relocatable object and a resource-only PE have no functions to find, and failing
those would turn a correct answer into an error
(`crates/unlace-cli/src/decompile_all.rs (classify_code_evidence)`). An
image where *nothing* is flagged executable cleared that test, so the packed case
answered `count: 0`, exit `0`, silent stderr: a successful run's voice for a file
an agent could still get a body out of. An image that declares an **entry point
inside one of its sections** carries code whatever its flags claim, so it is a
failure instead, and the message names the address and the section it landed in
and points at `--define-function`, which is the command that recovers the run.
Landing inside a section is the whole test: a PE with no `AddressOfEntryPoint` is
reported as entering at its bare image base, which no section covers, so the
resource-only case keeps its honest empty answer.

Two surfaces reach it. The console command is `function bounds <start> [<end>]
[as <name>]`
(`crates/unlace-console/src/console.rs (IfcUnlaceFunctionBounds)`),
which takes plain integers rather than the `parse_machaddr` address grammar
precisely because that grammar's `[space,offset,size]` size is indistinguishable
from the address width for a small size, and keys the name with `as` so a
declaration that gives a name but no extent cannot have its name read as the end
address. The CLI flag is `--define-function <start[-end][=name] | @file>`
(`crates/unlace-cli/src/funcdecl.rs`), repeatable, honored by
`decompile`, `decomp_all`, `functions`, `decompile-graph`,
`disassemble`, `read` and `raw-pcode`.
`end` is exclusive. The script surface emits the console command AFTER `read
symbols` and BEFORE the load, and the in-process surfaces apply the declarations
after `commit_pending_analysis`
(`crates/unlace-cli/src/decompile_all.rs (load_program)`): in both, a
declaration is applied after discovery has had its say, because it is an assertion
that outranks it. Durability is caller-carried — the `@file` form is the artifact,
and unlace does not write boundaries back into the image.

(unlace, issue #1438) **A declaration the image does not map** is still honored:
the entry enumerates, resolves by name and names its call sites, which is what a
routine in a boot ROM or another module, called at a fixed address, needs. What
a declaration cannot supply is bytes, so `declare_function` measures each one
when it is made against the loader's shared byte map — the map the lifter refuses
unmapped instructions by, rather than a staged `load_fill`, which can answer out
of a padded window — over `[start, end)`, or the entry byte alone when no end was
given (`crates/unlace-console/src/declaredbytes.rs`). A segment the
image declares inaccessible (a Mach-O segment with no initial protection, such as
`__PAGEZERO`, which the byte map serves as zero fill) is not counted, and neither is
the last byte of the address space, which ends no half-open extent and which the
lifter never treats as mapped. A loader with
no shared map is asked through its section table, and one with neither through a
probe of the entry. The outcome is `mapped`, `partial` (the entry is mapped and
the extent runs past the mapped bytes; the first unmapped byte is kept) or
`unmapped` (the entry itself is not mapped), stored beside the declared extent
and read back as one sentence per declaration that is not `mapped`
(`crates/unlace-console/src/engine.rs (ConsoleProgram::declaration_notes)`).
Every surface says it the same way: the in-process ones print each sentence as a
`warning:` once per process right after the declarations are applied (a `--jobs`
worker, which loads the same declarations, prints nothing), the console's
`function bounds` writes it to the transcript, from which the script surface
relays it, and the `--json` documents carry it in a run-level `notes` array and
put a `declared: {bytes}` object on each declared entry's record. Both keys are
absent from a run that declared nothing, so its documents are unchanged. Nothing
about the decompile changes: an unmapped entry is still refused by the command
that needs its bytes, and a partial extent still bounds flow where it was
declared to end.

(unlace) **Caller assertions (`--assert`).** Declared boundaries are one fact an
agent can state; the assertion plane is the rest of them. Everything the engine
knows about a program it derived, and the console has long carried the commands
that correct each derivation — `rename`, `retype`, `map param`, `map return`,
`map address`, `comment instruction`, `parse line` — while none of them was
reachable from the `unlace` binary, whose generated script emitted a fixed
vocabulary (`option`, `read symbols`, `load`, `kassert`, `function bounds`,
`decompile`).

A **directive** is one line of an intent-keyed vocabulary — an agent does not have
to know that renaming is P9 to rename something — parsed by
`crates/unlace-console/src/assertsyntax.rs` (shared with the in-browser
front-end; `crates/unlace-cli/src/assertdecl.rs` keeps the console-script
lowering) and applied by
`crates/unlace-console/src/assertions.rs`:

| directive | lowers to | writes at |
|---|---|---|
| `function <start>[-<end>][=<name>]` | `function bounds` | P1, the `--define-function` spelling |
| `typedef <C declaration>` | `parse line` | P5 type-propagation |
| `prototype <func> <C declaration>` | `map prototype` | P4 prototype-source |
| `data <addr> <C typedeclaration>` | `map address` | P5 const-pointer |
| `param [<func>::]<i> <storage> <C typedeclaration>` | `map param` | P4 prototype-source |
| `return [<func>::]<storage> <C typedeclaration>` | `map return` | P4 prototype-source |
| `comment [<func>::]<addr> <text>` | `comment instruction` | P9 external-refinement |
| `flow [<func>::]<addr> branch\|call\|callreturn\|return` | `override flow` | P2 flow-classification |
| `callee [<func>::]<callsite> <name\|address>` | `override indirect` | P2 flow-classification |
| `callproto [<func>::]<callsite> <C declaration>` | `override prototype` | P4 prototype-source |
| `name [<func>::]<symbol> <newname>` | `rename` | P9 naming-policy |
| `type [<func>::]<symbol> <C type>` | `retype` | P5 type-propagation |
| `format [<func>::]<addr> hex\|dec\|oct\|bin\|char [<value>]` | `force constant` | P9 literal-format |
| `isolate [<func>::]<symbol>` | `isolate` | P6 merge-aggressiveness |
| `readonly <addr>+<size>` | `readonly` | P1 code-data-partition |
| `volatile <addr>+<size>` | `volatile` | P1 code-data-partition |
| `bytes <addr> <hex\|@FILE>` | `override bytes` | P1 code-data-partition |

`map address` retains an object's outer `volatile` qualifier and marks a
global object's entire byte range volatile, so `--assert 'data 0x20000 volatile int cursor'`
has the same access semantics as a separate volatile range assertion.
Declarator binding matters: `volatile int *p` qualifies the pointed-to data,
while `int *volatile p` qualifies the mapped pointer itself. An array inherits
its element qualifier, including through nested arrays and typedefs. The property
comes from the resolved type: `typedef volatile int VolWord;` followed by
`data 0x20000 VolWord cursor` marks the mapped word volatile, while a pointer to
`VolWord` does not make the pointer's own storage volatile. Function-local mappings
carry the symbol attribute only;
the global property map does not describe stack-local storage. Volatility remains
a storage property.

Four application points, and the ordering between them is forced rather than
stylistic. **Image-scoped** directives state what memory holds before anything
reads it. `bytes` replaces the mapped bytes at an address with the caller's own
(`assertions::apply_image_scoped` -> `LoadImage::unlace_overlay_bytes`, implemented
by the object and TE loaders' `overlay_span` methods);
`readonly` and `volatile` OR one boolean
Varnode property over a memory range, and must be stated before the image's
symbols are mapped: `Scope::addMap` folds the range property into each
`SymbolEntry` as it maps it (`database.cc:1156-1158`) and never consults the range
again, so a property painted afterwards is silently inert over every address the
loader named. The generated console script therefore emits them ahead of `read
symbols`; the in-process surface, where `bootstrap_from_object` has already read
the loader's symbols before a caller can say anything, re-applies the property to
the symbols the range covers (`assertions::paint_property`). Both surfaces then
render the same C. `bytes` is bound by the same ordering for a different reason:
the bytes it states are the INPUT to every later decode, and nothing re-reads an
address it has already lifted, so it is applied ahead of the analysis commit on
both surfaces (`load_program` before `commit_pending_analysis`; the script's
image slot before `read symbols`). It is the one fact a loader cannot derive at
all — a packer's plaintext exists only once the packer has run — and the recorded
workaround was patching a copy of the executable with an external script
(`tests/cli/byte-overlay-assertion-recovered.json`). The overlay lives in the
load image and nothing is written to disk. Two limits follow from where it lands
and are reported rather than papered over: an address no loaded segment maps is
REJECTED naming the span, since inventing backing store would decompile a program
the caller never described; and the loader's analysis passes have already run over
the file image, so function discovery does not see a recovered layer — its
functions are declared with `function`/`--define-function` in the same assertion
file. **Program-scoped** directives (`function`, `typedef`, `prototype`,
`data`) are applied right after the analysis commit
(`ConsoleProgram::set_assertions` + `assertions::apply_program_scoped`, called
from `crates/unlace-cli/src/decompile_all.rs (load_program)`), for the
same reason a declared boundary is: an assertion outranks discovery.
**Function-scoped** directives (`param`, `return`, `comment`, `flow`,
`callproto`) become
decompile SEEDS (`assertions::function_seed`), because a prototype fact is
consumed at flow time and cannot be applied afterwards. **Symbol-scoped** directives (`name`,
`type`) can only be applied to an already-decompiled function — the local they
name does not exist until a decompile has produced it — so
`crates/unlace-console/src/project.rs (decompile_targets)` decompiles,
applies them to the first pass's `Funcdata` (`assertions::apply_symbol_scoped`),
and decompiles again with the mutated local scope carried across as
`mapped_symbols`. That second pass is emitted only when such a directive bound to
the function, so every run without one costs exactly what it did before. The
script surface (`crates/unlace-cli/src/decompile/script.rs (build_script_for_input)`)
emits the same facts at the same three slots, with the same conditional second
`decompile`.

(unlace) **`callproto` states the prototype of one call instruction.** A
`prototype` describes a function and reaches a call through the callee's symbol;
a call through a pointer or a register has no such symbol, and a variadic
callback takes different arguments at each call, so the only place the fact can
be stated is the call itself. The engine has carried that store since the port
(`Override::insert_proto_override`, consumed by `FlowInfo::build_call_specs`
when the call spec is created), reachable only from the console's `override
prototype`. `crates/unlace-console/src/callproto.rs` is the one
parser both surfaces use: the declaration is the grammar `prototype` takes, the
trailing `;` is optional, and a parameter may be followed by `@<storage>` in
the spelling `param` takes, which rides in the pieces' `input_storage` so the
model places the remaining parameters around it; a `@<storage>` after the
parameter list is the return's `output_storage`. The override is built under
the default model (`build_override_proto`; the pieces carry no model), so a
declaration naming any other calling convention (`__thiscall`) is rejected
rather than laid out under the wrong one, while an alias of the default model
with the same `this` handling (`<modelalias>`: `__cdecl` on x86-64 Windows) is
the default under another name and is accepted; `@<storage>` states a
non-default placement.
Two directives for the same call site keep the later one, and the earlier
reports `rejected` (`assertions::restated_call_prototypes`, used by both
surfaces). The in-process surface seeds
the pieces as the drive's per-call-site overrides (`FunctionSeed::proto_overrides`),
where a stated one outranks a format-string one discovered at the same address,
and the script surface lowers to `override prototype` in the function slot. A
call site is an address at which the followed function has a call spec, which
includes a tail jump treated as a call; any other address is rejected with `No
call is made at this address` — by the console command on the script surface,
and by `assertions::record_unbound_call_prototypes` against the decompiled
function on the in-process one. Like `flow`, the directive withdraws the
`callwide` whole-image proof, which did not see it. A stated prototype locks
the call's inputs, and `calltargettype` (chapter 05) still gives the target of
such an indirect call the stated type, so the call stays one C can make.

(unlace) **A symbol-scoped directive reaches the register locals too, by mapping a
Symbol over their storage.** `name`/`type` resolve their target through
`ScopeLocal::query_by_name`, which sees only the locals a `Symbol` backs: the
stack slots and the parameters. Every register-resident local unlace prints
(`v6 // rax`) is a HighVariable the naming pass named directly, with nothing in
the scope behind it, so the plane could not name the majority of a function's
variables — while `unlace decompile --help` taught `type v2 char[16]` on exactly
such a name. When the scope answers nothing,
`crates/unlace-console/src/hightarget.rs` looks the printed
identifier up among the HighVariables, takes the name representative's storage
and `Varnode::getUsePoint`, and maps an isolated, locked Symbol there — the
mapping `type varnode %RAX(pc) <type>` already made, keyed by the identifier the
printer chose instead of by a hand-written varnode specifier. `linkSymbol`'s
`query_container_for_link(addr, usepoint)` then binds it on the second pass, and
`assertions::carried_usepoint_symbols` carries it across the in-process surface's
IR rebuild.

`format` and `isolate` are symbol-scoped in the same way: each names
something only a finished decompile has, and takes effect in the second pass.
`format` names a constant by the address of the instruction that reads it
(`crates/unlace-console/src/constformat.rs`). The candidates are
the integer constants the live operations at that address read, leaving out the
inputs that are not printed as numbers (a LOAD or STORE space id, a user-op
index, a branch, call or return target, a SUBPIECE truncation, a PTRSUB offset,
a PTRADD element size) and a constant whose read-facing type is an enum, which
prints as the enum's names whatever its format; when only such a constant is
read the rejection says so. One candidate value needs no more; several need the
directive's `<value>`, and the rejection lists the values so the caller can
pick. When no operation at the address reads a constant, the instruction may
have copied one into storage that copy propagation then removed (`mov ecx, 2`
whose value the call reads directly): the instruction is lifted again for its
COPY of a constant, and the constants of that value (cut to their own width,
since `mov ecx, 2` copies 8 bytes to an `int` argument) read after it and up to
the next instruction writing the same storage are the ones meant
(`constformat::propagated`); none left is rejected as folded into another value.
A `char` request is refused for a constant wider than 32 bits whose
value is not the sign extension of its low 32 bits, since the character
literal keeps only those bits. Each chosen constant gets
the EquateSymbol `force varnode` builds (`Funcdata::build_dynamic_symbol`,
anchored by the constant's dataflow hash) with the display format set and the
type locked, and `assertions::carried_dynamic_symbols` carries it to the
second pass, where the dynamic mapping finds the constant by its hash and the
printer reads the format. After the second pass `assertions::verify_formats`
looks for those constants again, holding a Symbol of that format; when
there is none the directive is refused, since the C then prints the constant
as before. The console spelling is `force constant <addr> <format> [<value>]`,
and its `decompile` prints `Rejected force constant ...` for the same check.

`isolate` resolves its name as `name` does and sets the Symbol's isolated flag
(`hightarget.rs (isolate_local)`); the console's `isolate` command is the
same function. A printed register local gets the isolated, type-locked Symbol
over its definition that a `type` stating its present type would map, and the
use-point carry brings it to the second pass. A stack local and a parameter
are isolated without a type lock, and reach the second pass by their storage
(chapter 06, `crates/unlace-bandb-base/src/p6_variables/isolated.rs`).

When a Varnode is created at an isolated local's mapped definition,
`Funcdata::set_varnode_properties` applies its exact, locked type before
inference propagates competing types. The lookup includes the definition
usepoint, so an input or a later reuse of the same register is not locked by
that assertion. A simplification that moves the existing output preserves
its type lock; ordinary recovered local types remain inference hints.

A parameter edit also crosses the prototype store. The standalone engine keeps
its parameter Symbol separate from its prototype entry, so replaying only the
Symbol can leave the old name or type in the signature while the body reads an
uninitialized local. `crates/unlace-console/src/paramasserts.rs`
matches locked
parameter Symbols by category, slot and input storage, and carries their edited
names and types through the existing parameter-map seed. When any parameter
changes, the complete input list keeps its recovered slots, storage and parameter
properties. The declared output and calling convention remain the original
prototype's. Both the in-process second pass and the console rebuild consume
these maps; the console retains them for subsequent decompiles. Ordinary local
Symbols continue to use their scoped storage maps. Parameter Symbols are
excluded from those generic maps: replaying one as a locked local can split it
from the forced prototype input, leaving a branch condition or return reading
an uninitialized local even when the signature carries the edited name.

A printed register alias of a later value uses the local-symbol channel instead.
It may share an input parameter's register when the definition identity and
storage width identify the later value independently. Replay must preserve both
Symbols: parameter creation checks the entry usepoint, type seeding checks each
Varnode's definition usepoint, and naming and declaration emission retain the
selected Symbol identity. Renaming the later local then changes its assignments
and call uses while entry comparisons continue to read the declared input.

Three properties of that mapping are load-bearing, each measured on
`sub_1005350` of the `graphy` VM:

* **The usepoint is not decoration.** Mapped with an invalid usepoint — the
  whole-scope mapping an ordinary stack local gets — the entry matches every read
  of the register in the function, more than one high binds it, and the printer
  declares the storage twice (`unsigned long *v6; // rax` beside a bare
  `unsigned long v6;`) in a body that uses both. That is invalid C, so the target
  carries the representative's own use point.
* **The Symbol is left for the naming pass to number.** Binding the printed
  identifier back as a namelocked Symbol keeps the caller's name on the variable,
  and is also invalid C: the `vN` allocator does not consult the scope, so it
  hands the same `v5` to an unrelated temporary and the body declares `v5` twice.
  A bare `type v6 <T>` therefore states no name, and the retyped local can come
  back under a different number; its storage comment is what identifies it across
  the two passes, and `type v6 <T> <newname>` pins a name outright.
* **Synthetic storage needs a dynamic anchor.** A `unique`-space temporary is
  renumbered on every IR rebuild and a `join` is a synthetic register pair, so a
  Symbol mapped over one binds nothing on the second pass and survives as a
  declared-but-unused local while the variable the caller aimed at is unchanged.
  Such targets use the dynamic-hash channel
  (`Funcdata::seed_dynamic_recommendations`). Before reporting `applied`, the
  resolver verifies that the hash selects the same HighVariable and width;
  unresolved or ambiguous identities are rejected.

(unlace) **Every `name`/`type` in one batch reads its identifier against the same
pass.** A batch is the directives applied between two decompiles: the
in-process surface's list, or the script's `rename`/`retype` lines. Mapping a
register local's Symbol used to clear the analysis (after upstream
`IfcTypeVarnode`), which emptied the HighVariables the next directive looks its
identifier up in, so of two independent renames the second always answered
`No symbol named:`, in either order. Nothing needs that clear -- both surfaces
rebuild the IR from the scope for the second pass -- so the pass is left intact,
and `Funcdata::unlace_directive_symbols` records every Symbol the batch renamed,
retyped or created, keyed by the identifier the pass printed for it.
`crates/unlace-console/src/hightarget.rs` then gives an identifier
two readings, in order:

1. the variable the pass printed under it, whatever an earlier directive renamed
   it to, so directives on different locals do not depend on their order and
   `name a b` with `name b a` swaps the two (the untouched locals' `vN` defaults
   skip the names the swap locked; chapter [06](06-variables-and-merge.md));
2. otherwise the variable an earlier directive in the batch gave that name, so
   `name v1 rc` followed by `type rc unsigned int` retypes `rc`.

Where both readings exist and name different variables, nothing says which was
meant: after `name v1 v2`, the identifier `v2` in `type v2 unsigned int` or
`name v2 x` is both the variable printed as `v2` and the one just given that
name, so the directive is rejected as `Ambiguous name: v2 is both the local
printed as v2 and the local printed as v1 (now v2)`, and the message says `(now
tmp)` after the first when an earlier directive renamed it away. The one
exception is a `name` directive whose new name the pass also printed, on a
variable that still carries the identifier: `name v2 v1` after `name v1 v2`, or
each step of a rotation. That caller is permuting the names it was shown, so the
first reading applies; the second would only undo or chain the earlier rename
onto a name another local still prints. A second directive on a local the batch
already mapped edits that Symbol rather than mapping another, and it keeps the
register's width, so `type rc char *` on a 4-byte register is still `Storage is
4 bytes, the stated type is 8`. Different-width register locals whose storage overlaps --
`char *s; // rax` and a later `uint4 v1; // eax` -- can receive distinct
Symbols when their definition identities distinguish them. The second pass
retains both values instead of folding the narrower value into `s._0_4_`.
On the stack, `name v2 credbuf` followed by
`type v2 char[8]` now retypes `credbuf` where it used to be rejected, and still
maps one Symbol over the slot.

Locals that the first pass already distinguishes may bind separate
Symbols when `(storage, width, definition usepoint)` uniquely identifies each
selected HighVariable. Their logical CFG covers need not be disjoint: copy
propagation can keep an earlier register value live through a saved copy after
the register is reused. The replay mapping retains its definition usepoint and
is isolated from speculative merges. These identities survive separate console
decompiles, including mixed-width locals and later reuse of parameter registers.
Definitions sharing one native instruction address use a verified dynamic-hash
anchor; an unresolved or ambiguous anchor still rejects the directive.
Type seeding uses the definition usepoint, and naming retains the selected SymbolId;
a storage-only re-query must not attach another lifetime's name or type.

Console `rename` and whole-variable `retype` edits carried by `PriorNames`
survive switching to another function and returning within the loaded program.
`IfaceDecompData`
records the replay after an explicit edit, keyed by the resolved entry address
and its address space. An untouched function gets its own fresh analysis. The
replay uses the existing definition identities and numbering context to find
the edited local. The active function continues to carry its current edits
directly across rebuilds. Later edits replace the saved replay for that entry,
and explicitly loading the already-selected entry clears its replay and starts
a fresh local analysis. Clearing the architecture clears the session records.

(unlace) **A `prototype` directive binds to `<func>`, whatever name its declaration
carries.** The operand says which function the signature describes; the
declaration supplies the return type, the parameter types and the parameter
names. That is what makes the directive usable on the function an agent has just
worked out — `prototype sub_1400055e0 void *sha256(void *out,void *input)` — where
the whole point is that the declaration is written under a name the image does
not use. The in-process surface has always overwritten the parsed
`PrototypePieces::name` with `<func>` (`assertions::apply_prototype`); the script
surface lowered the directive to `parse line extern <decl>`, which is keyed by the
DECLARED name (`Architecture::setPrototype`'s `queryFunction(basename)`), so a
renaming declaration parked a signature on a fresh symbol nothing referenced and
left the selected function with its recovered one — silently, and `exit 0` even
under `--assert-strict`, because the console reported no error for a prototype it
had genuinely parsed. The console spelling of the directive is therefore
`map prototype <func> <C declaration>`
(`crates/unlace-console/src/console.rs (IfcUnlaceMapPrototype)` ->
`ifacedecomp.rs (bind_prototype)`), which takes the target as its first token and
parks the pieces under it; `parse line extern` keeps its upstream meaning.

(unlace) **A declaration in IDA's dialect is read as C first.** `prototype`,
`callproto` and `parse line` (so `typedef` too) pass their declaration through
`crates/unlace-console/src/idaproto.rs (read)` and `(prepare)` before the
grammar: IDA's convention names become the default where the compiler spec does
not declare them (kept, and so rejected, on 32-bit x86, where they move
arguments), `__usercall` locations become the `@` storage `callproto` already
places (`callproto.rs (split_storage)`, `(place_storage)`), each the target's
register of that name, else of that name in upper case (x86's `EAX` for IDA's
`eax`; AArch64's `x0` as written), and dropped from a `typedef`
(`idaproto.rs (without_storage)`), whose type carries no locations; IDA's integer and
sized names become C types, its argument marks are dropped, `()` reads as
`(void)`, and a qualified or template C++ name (`std::__1::vector<wchar_t>`) or an
Objective-C method name (`-[NSString length]`) folds into one identifier, the
template one spelled as the `.til` converter spells the library's type
(`unlace-analysis protos/til.rs (c_name)`), which also renders a library's
function types (`WABOPEN`, so `WABOPEN *` names one), except under a 32-bit
convention an abstract declarator cannot carry. IDA's enum base written as one word
(`unsigned__int8`) is split, a negative enumerator of a signed base that IDA
writes as its unsigned bits becomes the negative decimal, an unnamed bit-field
is named `pad<n>`, an anonymous member written as its type alone (`struct
Outer::$::$A;`, `$A;`) is named `anon<n>`, an array of unstated length is a
pointer in a parameter and dropped as a record's flexible last member, and an
empty record body leaves a record of unknown members
(`idaproto.rs (signed_enums)`, `(name_bitfields)`, `(unsized_arrays)`). A
`__attribute__((packed))` record is defined by `idaproto.rs (define_packed)`
at its packed layout (each member after the one before, aligned to one byte),
which the grammar cannot lay out; one with a bit-field is refused. Before parsing,
the types the declaration names are interned: IDA's 128-bit and vector types,
the C library types of the type library the image matched
(`typelib.rs (intern_named)`, the libraries `typelib::seed` reads for the
imports, recorded per program as a `typelib::Choice`), the glibc and kernel
integer typedefs IDA's Linux libraries spell, on a Mach-O the Objective-C
runtime names (`id`, `SEL`, `Class`, `IMP`, `BOOL` of the target's width,
`instancetype`, `NSInteger`, `NSUInteger`, `CGFloat`) when no library defined
them, and a record of unknown members for a folded C++ class or an
Objective-C method's class that is only pointed to; a prototype that passes or
returns such a record by value is refused (`idaproto.rs (check_by_value)`).
Only words in a type's position are looked up (`idaproto.rs (type_words)`),
never a declared member, parameter, enumerator or typedef name, the name a
function or function type declares, or the tag a definition declares.
Character and string literals pass through unchanged. A
record defined inside another is defined first as its own record
(`idaproto.rs (hoist)`), since the grammar reads no nested definition; a tag it
makes up skips any the declaration spells or the program has, and a nested
definition that does not parse fails the declaration. `map prototype`
(`ifacedecomp.rs (bind_prototype)`) parses through the same
`assertions.rs (parse_prototype)` as the in-process surface, and a declared
`__noreturn` on the function itself (not on a callback parameter) applies
`noreturn` to the target.

(unlace) **An IDA location is placed where the engine can hold it.** A
location other than one register keeps IDA's spelling (`@<edx:eax>`) through
the rewrite and is dropped from a `typedef` like a register; `callproto.rs
(storage_address)` hands it to `idaproto.rs (location)`, which places it
against the target following libida's `print_argloc` syntax: `^off[.width]`
is the stack argument `off` bytes above the stack pointer at the call (the
cspec's `<returnaddress>` size above the entry stack pointer when the return
address is on the stack, else the entry stack pointer); `reg^off.width` is
that many bytes above the register's least significant byte; `hi:lo` and a
scattered `off:piece,...` whose pieces tile the value are a join
(`AddrSpaceManager::find_add_join`), most significant piece first, register
and stack pieces alike. A register is found as written, in upper or in lower
case (`idaproto.rs (find_register)`), and a bare register name in `callproto`
storage the target lacks is an error rather than a register-space offset. A
location whose width is not the type's, a gap or overlap, a register-relative
`[reg+off]` and a fixed address are rejected with the reason. IDA's shifted
pointer `X *__shifted(T, delta)` becomes the name `idaproto.rs (shift)` gives
it, which `(prepare)` defines as a formal relative pointer
(`TypeFactory::get_type_pointer_rel_full`, parent `T`, offset `delta`), so its
accesses resolve through `T` and print as `ADJ(p)->field`.

(unlace) **`<func>` is a name first and an ENTRY ADDRESS second.** Both surfaces
resolve the operand through
`crates/unlace-console/src/assertions.rs (resolve_proto_target)`. An
existing name first goes through the same public `ConsoleProgram::resolve_entry`
contract as decompilation: aliases canonicalize to their entry, a PE import
slot/thunk pair narrows to its lone executable thunk, and two executable
definitions are rejected as ambiguous rather than chosen by symbol-table order.
The result parks by that entry address. An unresolved name stays pending by name,
which preserves the console workflow where `map prototype main …` precedes the
symbols it describes; failing that, a hexadecimal operand that a function starts
at binds by address. The address form exists because parking by name is not
always expressible. The park is the callee's `FunctionSymbol`, and the READ side
— `ArchContext::callee_proto_pieces`, which `ActionDefaultParams` consults per
call site — is keyed by the callee's ENTRY ADDRESS. Before this canonicalization,
a PE import thunk and the IAT slot it jumps to were two FunctionSymbols with the
same name, the global by-name query answered with the slot while every direct
call targeted the thunk, and the directive was accepted, reported `applied`, and
read back as nothing. An explicit address also goes through
`Architecture::set_function_prototype_pieces_at`, the same address-keyed door the
DWARF and demangled-signature passes use. `pieces.name` is set to the resolved
function's own display name, so an address operand states a signature without
renaming the function to its VMA. A `0x`-prefixed operand that starts no function
is REJECTED with the address in the detail rather than parked under a key nothing
reads: `0x…` is not a C identifier, so such a directive is provably inert, and an
accepted-and-inert directive is the one failure an agent cannot see. A bare hex
token is ambiguous with an identifier (`abc` is both), so it takes the address
path only when it resolves and nothing of that name exists, and never errors.
The same resolution serves the cross-function `param <func>::<i>` /
`return <func>::<storage>` qualifier.

(unlace) **A by-address selection installs its own symbol, so a directive can name
it.** `load addr <vma>` builds the `Funcdata` and follows flow from an address
without installing a `FunctionSymbol` there (the symbol-table `addFunction` is a
later boundary), which is fine for printing C and fatal for the assertion plane:
the resolution above reads the symbol table, so `unlace decompile <bin> 0x401571
--assert 'prototype 0x401571 …'` emitted the function in full and answered
`rejected: no function starts at 0x401571` — the address it had just decompiled —
while the identical directive bound the moment the same run selected the function
BY NAME. Pointing `--addr` at an address claims a lift entry, but does not
override loader knowledge that the address is an import pointer. The generated
script ensures a symbol exists
(`crates/unlace-cli/src/decompile/script.rs (build_script_for_input, selected_vma)` ->
`function symbol <vma>` -> `ConsoleProgram::ensure_function_symbol`) between the
caller's own `--define-function` declarations and the program-scoped directives.
It is the symbol-table half of `--define-function <start>`, and it is skipped
when the caller declared that start themselves, whose extent a second bare
declaration would clear back to unbounded. Only an explicit declaration records
body provenance; the implicit symbol cannot turn an IAT word into code. The
symbol is the SELECTION's alone: an operand naming some other address that starts
no function is still
rejected, which is the only signal an agent gets that a directive is inert
(`tests/cli/prototype-assertion-rejects-explicit.json`). Installing the symbol
preserves why that address exists — an import's synthetic address stays an
`UndefinedExternal`, so an addressed import keeps answering with its
external-symbol note rather than `not mapped in this input` — and folds the
ARM/Thumb mode bit out of the address, so the declaration lands where every later
resolution of it looks. The program-scoped directives apply the `function` declarations first, so a directive may name a function a later declaration introduces, then the `typedef`s, then the rest in order. A type that holds another by value can be defined only after it, and a header or a database lists its types in its own order (ComRAT's `RSAPublicKeyContainer` holds a `std_vector_uchar` listed after it), so a rejected `typedef` is retried once the others are in, until a pass defines none (`assertions::retry_typedefs`); on ComRAT that takes the rejected definitions from 110 to 42 and lets `type ... struct RSAPublicKeyContainer vRSAKey` land.

(unlace) **A by-address selection inside another function is said to be one.**
Pointing `--addr` at an address is how an entry discovery missed gets
decompiled at all, so a selection that starts no inventory entry is decompiled
from where it points rather than refused or moved. The same command at an
address inside a function discovery did find printed a `sub_<addr>` body that is
a fragment of its neighbour, with nothing to say so, and such fragments were
cited as function entries (issue #1039). The fragment's `sub_<addr>` name
selects the same address, so the question is asked of the address a selection
RESOLVES to, whatever its spelling — a name, a numeric address with or without
the Thumb mode bit, an object's section coordinate: the canonical entry
immediately below it whose inventory size — the address-contiguous clip `unlace
functions` reports, or a declared extent — reaches past it
(`crates/unlace-console/src/engine.rs (ConsoleProgram::entries_containing)`,
which enumerates the inventory once for a whole batch of targets). An address
that is itself an entry, or that no extent covers, has no answer. `unlace
decompile` asks the console with `function containing <selector>` before
installing the selection's symbol and reads the answer off the transcript; the
in-process surfaces (`decompile --json`, `decomp_all`)
ask about the targets their selection already resolved and deduplicated
(`crates/unlace-cli/src/interior.rs (selections)`), and an unfiltered
run, which selects inventory entries only, asks nothing. `decompile-graph` does
not ask: it keeps only executable inventory entries, so it never decompiles an
interior target. Each prints
one `note:` per record on stderr naming the containing function and the offset,
and the JSON record of such a target carries it as `interior_to`. The key exists only
there, so `unlace decompile --json` of an entry stays byte-identical to its
`decomp_all` record, and the exit status and the C are unchanged. A
`--define-function` at the address registers an entry there before the
question is asked, which is how a caller says the fragment is meant.

(unlace) **The C the assertion plane accepts is the C it prints.** Six directives
carry a C declaration, and every one of them goes through the console's
C-declaration grammar (`crates/unlace-console/src/grammar.rs (CParse)`),
a port of upstream's `grammar.y`. Upstream has no scalar keywords at all: a base
type is whatever `TypeFactory::findByName` answers, so only Ghidra's own `int4` /
`uint8` / `float8` core-type names parse. unlace's printer, though, spells those
types the way the target's own compiler would (§9,
`crates/unlace-emit/src/p9_emit/ctypes.rs`), which left the two
halves speaking different languages: a declaration unlace had just emitted could
not be pasted back at it, and the manual's own example
(`prototype authenticate int authenticate(char *user,char *pass)`) was rejected
as a syntax error.

The declaration lexer retains its 65,536-byte line limit, but sizes its scratch
buffer to the smaller of that limit and the input length, plus one EOF lookahead
byte. Short type assertions do not allocate a full maximum-length line; long
declarations and line-limit errors retain the same behavior. A newline that
finishes a token is consumed only after extracting that token, allowing a type
and its declarator on separate lines. An unterminated quoted token reports a
parse error instead of resetting the buffer underneath the token. EOF after
whitespace or a completed comment ends the declaration rather than producing a
spurious token, so a file may end with a newline.

The grammar therefore also accepts the standard C scalar specifiers
(`crates/unlace-console/src/grammar.rs (CParse::scalar_specifier)`):
`void`, `char`, `short`, `int`, `long`, `float`, `double`, `signed`, `unsigned`,
`_Bool` and `wchar_t`, in any legal combination and in every position a type may
appear — a return type, a parameter, a `type` / `param` / `return` / `data`
operand, a struct field. A run of these keywords names ONE base type, and its
width is read from the compiler spec's `<data_organization>` rather than from a
fixed table, so `long` is eight bytes on LP64 and four on LLP64 — the same
source, read the same way, that §9's speller prints them back out from. A
combination that is not a C type (`short long`, `float int`, three `long`s) is
rejected by name rather than as a bare syntax error, and a keyword whose width
the compiler spec never declared names nothing on that target and is rejected
too, rather than resolving to a zero-sized type.

The Ghidra vocabulary is untouched and still wins: a run of exactly one keyword
is resolved by `findByName` first, so `void`, `char` and any host-supplied type
that happens to be spelled with a keyword resolve to exactly the interned type
they always did. Only combinations, and the keywords the type factory does not
name, take the width-driven path.

(unlace) **An `enum` is laid out and numbered as C lays it out.** Upstream's
`newEnum` interns every parsed enum at the type factory's `enumsize`, which
`setupSizes` fills with the default data space's address size — eight bytes on
x86-64, AArch64 and every other 64-bit target — so a struct member after an enum
field landed four bytes past where the compiler put it
(`struct Packet { enum Mode mode; float gain; int value; }` read `value` as
`gain`). And `assignValues` numbers an enumerator with no `=` from one past the
largest explicit constant, so `enum Color { RED, GREEN, BLUE }` was 1, 2, 3 and a
function returning 2 printed `return GREEN;`. The grammar now follows C
(`crates/unlace-console/src/grammar/enumlayout.rs`): an enumerator
with no `=` is one past the enumerator before it, the first zero, and the enum
takes the underlying type gcc and clang give it (MSVC, which always uses `int`,
agrees on the width whenever every constant fits `int`). With no
negative constant that is the first of `unsigned int`, `unsigned long` and
`unsigned long long` that holds every constant; with one it is the first of
`int`, `long` and `long long`, and the enum is signed, which is what makes
`enum Sign { NEG = -1, ZERO, POS }` four bytes wide and lets `e < ZERO` read as
a signed comparison. The widths come from the compiler spec's
`<data_organization>`, and no vendored spec declares an enum size of its own.
Bare-metal ARM is the exception the spec cannot see: gcc for `arm-none-eabi`
defaults to `-fshort-enums`, so its enums are as narrow as their constants. A
C23 fixed underlying type (`enum Small : unsigned char { ... }`) states that
layout, or any other: it sets the width and signedness outright, may be any
integer type or `_Bool`, requires the body, and refuses a constant the type
cannot represent rather than truncating it. C lets two enumerators share a
constant (`enum Op { NOP, ADD, SUB, LAST = 2 }`); the enum's value map names a
value once, so the first enumerator keeps it and the later alias is not
recorded. Only the C grammar interns an enum at a default width; DWARF and the
Ghidra wire give theirs explicitly and are unaffected.

(unlace) **A tag survives being declared.** `findByName` is also how the lexer
classifies every other identifier, so the moment `struct JSValue { … };` interns
the tag, `JSValue` stops reaching the parser as an identifier and comes back as
a type name. Upstream's `struct_or_union_specifier` reads its tag from the
identifier terminal alone, which made the second mention of any struct — `struct
JSValue` as a return type, a parameter, a field — a bare syntax error, while a
typedef alias for the same structure worked. The tag position therefore accepts
a type name as well (`crates/unlace-console/src/grammar.rs
(CParse::tag_identifier)`), and `enum` reads its tag the same way. The position
is unambiguous: a type name after `struct`, `union` or `enum` matched no
production before, with or without a body. Which type the tag names is still
decided by the construction action, not by the token — `oldStruct` rejects a tag
that names something other than a struct with the kind error it always had, so
`struct int4` is refused for saying `struct`, not for being unparseable.

(unlace) **A tag may be named before its body.** Upstream's `oldStruct` and
`oldUnion` reject a tag that names no type yet, so a record could not mention
itself (`typedef struct Node { struct Node *next; };`, or a callback member
`void (*cb)(struct Node *)`), two records could not point at each other, and the
forward declaration `typedef struct Node Node;` was refused. C declares such a
tag as an incomplete record, and the grammar now does the same
(`crates/unlace-console/src/grammar.rs (CParse::old_struct)` through
`TypeFactory::unlace_declare_record`). A tagged body declares its tag before its
members are read, so the members can name it; a member that holds an incomplete
record by value, or an array of one, is refused as C refuses it. A failed body leaves its tag declared but incomplete, so a pointer an
earlier declaration built still names the stub a later, correct body completes;
a failed anonymous body is discarded. `typedef struct Node Node;` keeps the tag under its own name, and
a typedef made of a record while it is incomplete is completed with the record.
A pointer built to the declared stub reads the completed record (chapter 05,
§5.1), so `node->next->next->value` prints as fields.

(unlace) **A repeated definition of the same type is a no-op.** Upstream refuses
a body for a tag that is already complete, and a typedef whose name already
names a type that is not a typedef of the very same `Datatype`. C allows both
when the type is the same (a typedef repeated for the same type, C11 6.7p3; a
tag defined again with the same members, C23 6.7.2.3), and an IDA database's
local types routinely repeat the platform library's (`struct stat`,
`socklen_t`, `pollfd`, a Windows SDK record) under its own typedef chains. A body
for a tag the factory already holds as anything but an incomplete record of that
kind (a defined record, a typedef, another kind) is therefore built in a scratch
record and compared with it (`crates/unlace-console/src/grammar.rs
(CParse::redefine_record)`), and a typedef that `getTypedef` refuses is compared
with the type its name holds (`parse_c`). The comparison
(`crates/unlace-console/src/grammar/redefinition.rs`) looks through typedefs and
qualifiers and asks for the same layout: the same kind (an enum counts as its
integer, an undefined scalar as any scalar) and size, members at the same
offsets with the same bitfield ranges and member types of the same layout,
arrays of the same count, pointers to types of the same layout, and an
incomplete record matching only a record of its own tag. Member names are not
compared; the existing type and its names stay. The same layout leaves the
factory untouched; a different one is refused under the error upstream gives
(`Cannot redefine a completed record`, `Identifier does not represent a struct
as required`, `Trying to create typedef of existing type`), followed by the
first difference, worded `<where>: <new> here, <existing> in the existing type`
(`member 2 (bInheritHandle) type: int8 here, int4 in the existing type`). The
console's `parse line` error carries that reason (`Bad C syntax: <reason>`), so
a rejected `typedef` directive says why.

Completing an incomplete record re-keys it in the name index as well as the
type tree (`crates/unlace-middle/src/substrate/dtype.rs
(publish_completed_record)`): upstream completes the record in place, so its
name entry is the completion. Keeping the stub's entry beside the completion
made a record completed twice — a `libctypes` shell is sized and kept
incomplete, then given members by a declaration — invisible to name lookup,
which found the stale sized shell, so `struct stat { ...; struct timespec
st_atim; ... }` was refused for an incomplete member right after `struct
timespec` had been defined.

Anonymous struct and union occurrences receive internal names before their
shells are interned (`crates/unlace-console/src/grammar.rs
(CParse::new_anonymous_record)`). The declaration text, data organization and
occurrence within that declaration determine the name, so separate occurrences
remain distinct while worker parse order does not change their C identity.
Repeated parsing checks the layout before reusing an existing occurrence.
Nested records therefore reach the emitted type definitions instead of becoming
`undefinedN` fields. An anonymous struct or union used directly in a typedef
keeps the declared typedef name.

(unlace) **A name that is also a type name is still a name.** The same
`findByName` classification reaches the declarator, where C says the identifier
being declared hides any type of that spelling. Upstream's `direct_declarator`
reads only the identifier terminal, so a variable or parameter named after an
interned type was a syntax error with the caret on its own name — and `code`,
one of the core types every compiler spec registers, is also the word an agent
reaches for when it declares an interpreter's instruction stream. The same
collision covers a tag or typedef declared earlier in the run, and on a `-g`
binary every DWARF type name the program uses. Two positions therefore admit a
type name: the specifier run stops at one once it has already named a type
(`crates/unlace-console/src/grammar.rs
(CParse::declaration_specifier_starts)`, and its `specifier_qualifier_list`
twin inside a struct body), and the name position takes it
(`crates/unlace-console/src/grammar.rs (CParse::declarator_identifier)`),
which together cover `unsigned char code`, `unsigned char *code`, `int4
(*code)(void)`, a struct field, an enum constant and the tail of a `a::b`
scoped name. Only the *unparenthesised* name position moved: `int4 (code)` is
genuinely ambiguous in C and keeps its abstract reading, a function of one
`code`. Every declaration that parsed before parses to the same type — the
first specifier of a run is unchanged, so `code *p` is still a pointer to
`code`, and the two positions that changed were both hard errors ("Syntax
error" and "Multiple type specifiers") before.

(unlace) **A `prototype` declaration may name its calling convention**, which is
the other half of speaking the target's own C: on Windows every declaration
worth pasting carries one. An identifier the loaded compiler spec registered as
a prototype model is classified as a function specifier rather than as a bare
identifier (`crates/unlace-console/src/grammar.rs
(CParse::lookup_identifier)`, upstream's `glb->hasModel`), so `__stdcall`,
`__cdecl`, `__fastcall` and `__thiscall` parse on an x86 Windows target and
`MSABI` or `syscall` parse on x86-64 gcc — while a spelling the spec does not
declare stays an identifier and the declaration is still rejected, so a
misremembered name cannot be silently dropped. C admits the specifier in two
positions and both are accepted: before the return type (`int __fastcall
f(int)`) and in declarator position, after the return type's `*` and before the
name (`void * __stdcall LoadLibraryExW(...)`, the spelling Windows headers and
Ghidra's own listings use, which the C-standard specifier run cannot reach
because it ends at the `*`). The same allowance covers a parenthesised
declarator, so the callback shape `int (__stdcall *cb)(int)` parses too. Naming
two conventions in one declaration is the error `addFuncSpecifier` already had a
diagnostic for, `Multiple parameter models`.

Where the named convention goes is §4: it is resolved against the architecture's
model registry and rides with the parked prototype, so the declared function's
parameter storage — and, for a callee, the storage a *caller* reads its arguments
out of — is assigned under the convention the operator declared rather than
under the target's default.

A qualified directive binds to the function its qualifier names: by name, or by
entry address when the qualifier is a `0x` address (`0x401a40::0x401ad4`, the
spelling `unlace idb` uses for every function), compared with the decompiled
function's entry (`assertions::binds_to`) rather than its printed name, which may
carry a namespace (`MessageDecryptor::DecryptAndVerifySignature`). The console
script surface compares the qualifier with the selection it knows: the name of a
by-name run, the entry of an `--addr` run (`assertdecl::names_another`).
A directive that names no function binds to the function being decompiled, which
is unambiguous only when the run selected exactly one; on a whole-binary run it
would silently mean *every* function that happens to have a `v2`, so it is
rejected there with a detail naming the `<func>::<operand>` form. Rejecting is the
design: every directive produces exactly one row in the run's report
(`ConsoleProgram::assertion_outcomes`, serialized as the `assertions` array of
every `--json` document and spoken on stderr on the human surface), because a
directive that is accepted and does nothing is worse for an agent than one that
errors. `--assert-strict` turns any rejection into a non-zero exit; without it a
rejection is reported and the run continues, so a batch of forty renames against a
re-decompiled binary does not lose the other thirty-nine to one stale name.
One class of rejection is fatal without it, and the report marks it `fatal`: a
directive the pipeline ACCEPTED and then REFUSED while applying it. A rename that
did not bind leaves a correct body one annotation short, and the caller can see
which one; a refused `flow` override leaves C that describes a control-flow graph
other than the one asked for, looking exactly as healthy as the C the caller
wanted, so silence there is the failure this plane exists to end.
Durability is caller-carried, as it is for boundaries: `--assert @FILE` is the
artifact.

(unlace) **Declarations from a header (`--types`).** A program built against a
library that unlace carries no table for shows that library's handles and option
codes as bare integers, and stating each prototype and enum as its own
`--assert` does not scale to a header. `--types <file.h|dir>` reads a header and
states its declarations on the same plane. `unlace_cheader::load_types` cuts the
text into top-level declarations: it blanks comments, skips `#` lines (a
`# <line> "<file>"` marker re-anchors the position it reports), ends a
declaration at a `;` outside braces and parentheses, drops a function body, and
looks through an `extern "C" {` wrapper. Each declaration becomes one
directive. One that starts with `typedef`, or that defines a `struct`, `union`
or `enum`, is a `typedef` directive. One whose first parenthesis outside braces
follows an identifier is a `prototype` directive for that identifier, so it
binds a function or an import of that name and parks for a name the image does
not have. Anything else (a variable, a forward declaration) states nothing and
is skipped. Identical declarations are stated once, which is what makes a
header that several others include harmless.

The C grammar behind `typedef` and `prototype` reads plain declarations only,
so the front end rewrites the spellings real headers use that it has no
reading for: compiler decorations are removed, an enumerator value or array
bound that is an integer constant expression over literals and earlier
enumerators is replaced by its value, an unsized array parameter is spelled as
a pointer, and `__builtin_va_list` is spelled `void *`, the storage every
supported ABI passes it in. The value is the one C gives the expression: each
literal takes its C type from its digits and suffix, operands meet under the
usual arithmetic conversions, unsigned arithmetic wraps at its width, and a
signed `<<` wraps as GCC and Clang define it. The width of `long` differs
between targets, so a `long` or `unsigned long` result is kept only while it
means the same at 32 and 64 bits. A hex or octal `LL` literal above the signed
64-bit range is unsigned under GCC and Clang but signed under MSVC, so it is
not folded. The loader reads headers before it knows the target, so `int` is
32 bits wide: on a target whose `int` is 16 bits (AVR, MSP430) a folded value
that overflows 16 bits is the 32-bit one. An expression C leaves undefined (a
signed overflow, including `INT_MIN % -1`, a shift by the width or more, a
division by zero), one that depends
on the target, one with a `char` or `short` cast, and one whose value the
grammar cannot read back (above the signed 64-bit range) is left as written,
and the grammar refuses its declaration: a declaration is stated with C's
value or not at all, because an enumerator that is off by a wrap can widen its
enum and shift every field after it in a record. A single literal the grammar
reads as C does is left as written; a binary literal and an enumerator name are
replaced, since the grammar has no reading for either. Clang's nullability
qualifiers (`_Nullable`, `_Nonnull`, `_Null_unspecified` and their
double-underscore spellings) are dropped, and a block pointer declarator
(`void (^done)(int)`, `typedef void (^block_t)(void)`) is spelled `void *done`:
a block is passed as a pointer to its block object, which is all a caller
sees (`cheader.rs (block_pointers)`). unlace runs no preprocessor unless `--types-cpp <cc>`
names one; then each header is piped through `<cc> -E` and the output is what
is cut.

(unlace `sdktypes`) **Declarations from the SDK a Mach-O was built against.**
`--option sdktypes <SDK root>` (default off) states the SDK's C declarations on
the same plane without the caller naming a header
(`crates/unlace-cli/src/sdktypes.rs (directives)`). The CLI reads the
image (the `--slice`/`--target` slice of a fat file): its architecture, its
`LC_BUILD_VERSION` or `LC_VERSION_MIN_*` platform (else the platform the SDK's
directory name implies), the frameworks it links and the names it imports. It
writes a temporary header that includes the umbrella header `<F/F.h>` of each
linked framework the SDK has, then each `usr/include` header outside `c++/`
whose text spells an imported name before a `(`, and runs the preprocessor
over it: the `--types-cpp` command, else `clang`, with `-E`, `-x c`,
`-isysroot <root>` and `-target <arch>-apple-<os>` added where the command does
not give them. When the preprocessor fails, every line of the temporary
header its diagnostics name is left out and it runs again (at most 32 times),
and the includes left out are named on stderr. The Objective-C `@interface`,
`@protocol` and `@implementation` bodies and the `@class` and forward
`@protocol` lines a C-mode run leaves in a framework's text are blanked, line
for line, and the text goes through `unlace_cheader::load_text`, the reader
`--types` uses: every record, enum and typedef becomes a `typedef` directive,
and a `prototype` directive is kept only for a name the image imports. These
directives go ahead of the `--types` ones, which go ahead of the caller's
`--assert`s, so both still win; program-scoped directives are applied after
the analysis commit, so a function the `objcsdk` reader also typed takes this
declaration. Their report rows carry `--option sdktypes <file>:<line>:`; they
are left out of `assertions[]` and stated as one stderr line (prototypes and
types applied, declarations not read, the first of those), and like the
`--types` rows they never fail a run. A non-Mach-O input reads nothing and
says so.

The header's directives are placed ahead of the caller's own, whatever the
order of the flags, and program-scoped directives are applied in order, so an
`--assert prototype` for the same function is applied last and wins. A header
prototype is otherwise a `prototype` directive like any other: it outranks the
signature DWARF and the built-in library tables give the same name, and it is
not checked against the code, so a header that does not match the binary is
believed. Types go the other way: the grammar does not redefine a completed
record or an existing typedef name, so a type that DWARF, a built-in table or
an earlier header defined keeps its first definition and the header's is a
`rejected` row. Each
directive's report row carries `--types <file>:<line>:` and the declaration; a
declaration the grammar refuses is a `rejected` row and a warning, the others
still apply, and such a row never fails the run, under `--assert-strict` too:
a header is loaded as far as it parses.

A `flow` directive is the sharpest of the function-scoped ones, and the only
one that changes which bytes are in the function at all. P2 classifies the flow
out of each instruction — branch, call, call-that-does-not-return, return — and
`FlowInfo::process` consults the per-function `Override` store
(`has_flow_override`/`get_flow_override`, then `Funcdata::overrideFlow`) before it
decides. The directive seeds that store: `assertions::seed_one` resolves the
address in the default code space, maps the caller's word through
`Override::string_to_type` (rejecting anything outside `branch`, `call`,
`callreturn`, `return` with a reason rather than dropping it), and parks the pair
in `FunctionSeed::flow_overrides`, which
`crates/unlace-console/src/project.rs (decompile_targets)` appends to the
derived overrides it already carries — the analysis's `call error(nonzero,…)`
no-return prunes — so a caller-stated fact wins the map insert at an address both
name. The script surface reaches the same store through the ported console
command (`unlace-console/src/ifacedecomp.rs (IfcFlowOverride)`), whose facts the
console re-seeds on every IR rebuild; the two surfaces render the same C. Because
the override is read at flow time, a type the engine cannot honour at that
instruction — `call` at an indirect call, which has no destination to make direct —
raises `Could not apply flowoverride`. That refusal REJECTS the directive; it does
not discard the function. `Funcdata::overrideFlow` gives up before it rewrites any
opcode, so the IR that follows is the one the same run without the directive would
have produced: `FlowInfo::process` records the refused `(instruction, flow type,
reason)` on the `Funcdata` (`note_rejected_flow_override`) and flow follows on.
Both surfaces then read that record back — the in-process one directly
(`assertions::record_rejected_flow_overrides`), the script one from the
`Rejected <command>: <reason>` line the console prints under the `decompile`
(`IfcDecompile`) — and turn it into the directive's `rejected` row, which is
`fatal`. This is the one refusal a caller cannot see in the output, so the C comes
back and the exit code carries the verdict. Aborting instead deleted whole
recovered bodies, and on the script surface it deleted them silently: nothing
looks for a `decompile` that raised, so the run exited 0 with the printer's
"structured blocks unavailable" shell and an empty stderr while `--json`, driving
the same engine in process, exited 1 on the same command. Every per-function abort
is now stamped onto the retained `Funcdata` (`set_unlace_pipeline_failure`) so that
shell names its reason, and the script surface reports the raised abort the way it
already reported the swallowed one.

A `callee` directive states where one indirect call goes. The engine cannot
derive the destination of `call *(%rax)`, and it already has the store for it:
the per-function `Override` keeps an indirect-call redirect, which unlace plants
itself when it resolves a call and restarts. The directive plants the same
redirect before flow (`crates/unlace-console/src/calleeoverride.rs
(plant)`). It first decodes the instruction at the call site and accepts an
indirect call or an indirect jump; a direct call, any other instruction and a
destination that is not a function entry are rejected with the reason, and
nothing is planted. A destination is a function name or a `0x` entry address.
The fact is parked on the architecture under the entry of the function that
holds the call, and P2 turns the call into a direct call to the callee, or the
jump into a tail call (02, *Call sites*). The script surface lowers the
directive to the console command `override indirect <callsite> <name|address>`
(`unlace-console/src/ifacedecomp.rs (IfcOverrideIndirect)`), which calls the same
`plant`. A call site the function's flow does not reach cannot be seen before
flow, so the engine records it on the `Funcdata` after the follow and both
surfaces turn that record into a `fatal` rejection, as they do for a refused
`flow` (`assertions::record_rejected_callee_overrides`, and the console's
`Rejected override indirect ...` line). The planted redirect is consulted before
any resolution of unlace's own, so the statement outranks a destination unlace
would have recovered (the import a GOT-slot call loads). Two `callee`
directives for one call site leave the later one planted; the same function
reports the earlier one rejected.

A `call` (or `callreturn`) override carries one more fact with it: the RET-call
chain it starts. `push <continuation>; push <target>; ret` is a call spelled
without a `call` instruction — the `ret` pops `<target>`, and the callee returns
to `<continuation>`, which is the address of the instruction right after the
`ret`. A body built out of them is one such `ret` per callee, and reclassifying
one link is not enough: P2 resumes at the continuation exactly as it should, meets
the next link's `ret`, and ends the flow there, so everything past the first
recovered call is dead and prints as `return;`. The caller gets one call and no
evidence the chain exists. So both surfaces extend the directive before they seed
it (`crates/unlace-console/src/retcallchain.rs
(unlace_chain_sites)`): a straight-line walk from the function's entry decodes each
instruction through a `PcodeEmit` that records each raw op and how the
instruction leaves, follows an unconditional direct branch, falls through
ordinary instructions, and stops at conditional or indirect control flow. A
single scanned path cannot prove that stores after a conditional dominate a
later RETURN. At each `CPUI_RETURN`, a deliberately small affine provenance
walk must prove that RETURN's destination came from a LOAD of a slot written in
the current straight-line run, and that the immediately adjacent continuation
slot contains this `ret`'s OWN fall-through address. Address equality alone is
not evidence: `push $next; add $word,sp; ret` discarded the matching slot, and a
store of `$next` to unrelated memory does not feed RETURN. An ordinary epilogue
has no in-run store feeding its popped value. A real `call` clears all
provenance because its callee may mutate the stack and volatile registers. The
walk clears provenance at every accepted link,
stops at the first `ret` that fails the test, at an indirect branch, at a decode
failure, at an address it has already decoded, and at the site/instruction caps;
and it reports nothing at all
unless the overridden address is itself one of the links it found, so a `flow
<addr> call` anywhere in ordinary code extends to nothing. The affine state
tracks COPY and constant INT_ADD/INT_SUB through the stack register, exact
STORE/LOAD slot identity including the p-code input-0 memory-space ID, overlap
invalidation, and the final RETURN input.
Constants used in affine arithmetic are sign-extended from their p-code
varnode width, so `[eax-4]` aliases the continuation at `entrySP-4` instead of
becoming a distant positive address. Register invalidation is byte-overlap
aware: a partial write to SP invalidates ESP-derived values and store facts.
An unknown pointer store clears remembered store facts; an unsupported
`CALLOTHER` clears all remembered provenance. Both the
ported console command and the in-process seed run it, so the script and
`--json` surfaces render the same C. Measured on the round-9 witness
(`tests/cli/flow-call-override-retain.json`): one directive against a 22-link body, which went
from `LoadLibraryA(s_40151e);` to the whole self-unpacking sequence.

The same bounded walk recognizes a chain reached from the function entry
without a directive (`unlace_entry_chain_sites`; the P2 `entryretdispatch`
recovery, DIV-168, always on). Before the shared
decompile step follows flow, every recognized link without an explicit caller
fact is seeded as `call`. Caller-stated flow classifications own their sites;
in particular, explicit `flow <site> return` vetoes an automatic CALL and is
not redundantly sent to the engine as a RETURN override on a raw RETURN. This
is deliberately not a general computed-RETURN conversion. A plain `ret`, a `ret N`, a return
through the incoming return-address word, a discarded exact-fall-through push,
an unrelated exact-fall-through store, and a computed return whose source lacks
the adjacent in-run store pair produce no sites and keep RETURN semantics. The
console's prefollowed-IR fast path is declined only when
the entry scan finds a link, because that IR was followed before the
derived calls were known. The site and instruction caps, continuation clearing, opaque-flow
stops, and multi-link behavior are the same code as the explicit override path
rather than a second recognizer.

The same provenance has a separate one-store classification, the
`pushimmediateret` recovery (DIV-170, always on). When RETURN pops the sole current-run
stack store and that exact store is an immediate, the shared decompile step
seeds BRANCH rather than CALL, with no fall-through and without registering the
target as a function. A second same-stack store declines so the adjacent-pair
form above cannot be stolen. As with `entryretdispatch`, any caller-supplied
flow fact at the RET wins; explicit RETURN is a clean veto. The complete P2
proof and negative boundary are specified in chapter
[02 — Lift & flow recovery](02-lift-and-flow.md).

A `readonly` range is the one directive whose effect depends on a second switch:
folding a read-only load into the value behind it is
`ActionVarnodeProps`/`Funcdata::fillin_read_only`, gated on the program-wide
`readonly` option, which is default-off. Asserting a range therefore turns that
option on for the run — a directive that paints a property and then declines to
act on it would be the accepted-and-inert failure this plane exists to end — and
it is applied ahead of the caller's own `--option`s, so an explicit `--option
readonly off` still wins. The reverse composition is not equivalent: the option
alone folds only what the loader already marked (section flags), which is why
`.data` that nothing writes needs the range and not the switch.

There is deliberately no `global` directive. `global add`/`global remove` are the
console commands `phases.toml` names as the `code-data-partition` exposure and
they are wired here onto `Database::add_range`/`remove_range`, but every stock
cspec's `<global>` already claims the whole default data space (`<range
space="ram"/>`), so on any ordinary image an added range was global before the
caller spoke; only the removal direction moves the C. Exposing an assertion that
is measurably a no-op would be the same failure the plane is built to avoid.

(unlace) **Load-time option variables.** Loader gates are consumed *inside* the
bootstrap — before any console `option` line can possibly run — so each gate's
value is a field of `LoadOptions` (`crates/unlace-middle/src/p0_knowledge/loadoptions.rs`)
that the load is given, and its variable is how a user states it. The CLI builds
those options from its invocation in `crates/unlace-cli/src/loadtime.rs (binding,
settings)`: `apply_to_command` hands the variables to a console subprocess through
that child's environment, and `invocation_options` and `load_options` give an
in-process load its options without writing the process environment. Repeated
options keep their final value. An omitted option leaves the inherited value
alone; an explicit `macho-arm64e off` states the off-token. The conversions
preserve each loader's accepted tokens and fallback behavior; runtime option
validation remains separate.

The default-on and opt-in boolean loader gates share
`crates/unlace-middle/src/p0_knowledge/options.rs (parse_env_toggle)`.
They trim Unicode whitespace and compare ASCII case-insensitively: `off`, `0`
and `false` disable; `on`, `1`, `true` and the empty string enable. Missing,
non-Unicode or unrecognized values retain that gate's default. Gates with
different vocabularies, such as relocatable-object loading, keep their own
conversion rules; these permissive loader tokens do not change the strict
runtime `on_or_off` parser.

| env var | option | read at |
|---|---|---|
| `UNLACE_IFUNCFPRET` | `ifuncfpret` | x86-64 IFUNC (`R_X86_64_IRELATIVE`) stub naming, `crates/unlace-middle/src/p0_knowledge/ifuncfpret.rs (IFUNCFPRET_ENV)` |
| `UNLACE_PPCAPU` | `ppcapu` | PowerPC32 e500 selection from an SPE APU note, `crates/unlace-middle/src/p0_knowledge/ppcapu.rs (PPCAPU_ENV)` |
| `UNLACE_CALLTARGETTYPE` | `calltargettype` | DWARF `DW_TAG_subroutine_type` import as a function prototype (on unless the option is set off, and never for Rust output), `crates/unlace-bandb/src/p5_types/calltargettype.rs (CALLTARGETTYPE_ENV)` |
| `UNLACE_CODESTRINGS` | `codestrings` | the code-section string rule of the string-literal pass, `crates/unlace-middle/src/p0_knowledge/loadoptions.rs (CODESTRINGS_ENV)` |
| `UNLACE_NAMELADDER` | `nameladder` | the undecorated-name retries of the prototype and no-return passes, `crates/unlace-middle/src/p0_knowledge/loadoptions.rs (NAMELADDER_ENV)` |
| `UNLACE_SWIFTTYPES` | `swifttypes` | whether the Objective-C pass leaves a Swift class's layout to the Swift pass, `crates/unlace-middle/src/p0_knowledge/loadoptions.rs (SWIFTTYPES_ENV)` |
| `UNLACE_MACHO_SLICE` | `--slice` | Mach-O fat-binary slice peel, `crates/unlace-console/src/engine.rs (select_macho_slice)` |
| `UNLACE_MACHO_ARM64E` | `macho-arm64e` | arm64e spec selection (on by default), `crates/unlace-middle/src/p0_knowledge/macho_arm64e.rs (MACHO_ARM64E_ENV)` |
| `UNLACE_ARM_ISA` | `--isa` | explicit ARM/Thumb `TMode` selection over the mapped code ranges, `crates/unlace-middle/src/p0_knowledge/loadoptions.rs (ARM_ISA_ENV)` |

The matching `option` is still applied afterwards so the run's configuration
record is honest.

(unlace) **Explicit load options.** The environment is the CLI's channel, not
the only one.
`crates/unlace-middle/src/p0_knowledge/loadoptions.rs (LoadOptions)`
holds every load-time setting: the load-time catalog options, the fat slice,
the `.pdb`, `.fid` and FLIRT paths, the Go release, and the `UNLACE_LOAD_OBJC`,
`UNLACE_LOAD_STRINGS` and `UNLACE_LOAD_MMAP` switches. A library caller passes it
through `crates/unlace-console/src/bootstrap.rs (Bootstrap)`.
Each gate first reads the options in force on its thread (`scoped`) and falls
back to its environment variable only when no options are in force.
Precedence is per load and never a merge. A load with explicit options reads
and writes no load-time environment variable: a field left at its default
means the shipped default, not the environment's value, and an unset ARM ISA
leaves the image's own evidence to decide instead of reading `UNLACE_ARM_ISA`. The ISA is the `arm_isa` field of the options: an environment-mode load reads it once, in `LoadOptions::from_env_for_load`, and an unrecognized value fails each load that reads it. A load
without options puts the environment in force on its thread for the whole
load, whatever another program has in force there, so the CLI and the
`bootstrap_*` entry points read exactly the variables they read before. The
built `Architecture` remembers which kind of load built it. An explicit
program keeps a copy of its options and re-enters them
(`Architecture::load_scope`) around its analysis commit, decompiles, name
lookups, assertions and console commands, so a later load with other options
on the same thread cannot leak into it. An environment program keeps reading
the variables live. A load-time `option` line updates both the program's copy
and the environment variable, so a later `load file` in the session still sees
it. `calltargettype` is the exception: its line sets only the decompile-time
switch, so its load-time half, the DWARF function-pointer mapping, follows the
load's options or `UNLACE_CALLTARGETTYPE`, never the console line. Scopes belong
to one thread and nest: the most recently entered live scope is in force, and
releasing a scope out of order removes only its own options.
Unlace enters and leaves its scopes inside each synchronous call; a caller that
enters one itself must not hold it across an `.await` on a shared executor
thread.

### Determinism

The same input gives the same output, byte for byte: across processes (each std `HashMap` and
`HashSet` draws a new hash seed per process), and across `--jobs` counts on the surfaces whose
contract says so. No pass may let the iteration order of a std hash container reach the output:
it iterates a `BTreeMap`/`BTreeSet` or an `FxHashMap` (fixed hasher), or sorts what it collects
before using it. `scripts/check_determinism.py` lints for new unordered iterations and decompiles
a fixed corpus twice and under two `--jobs` counts (docs/dev-setup.md, "Determinism"). Four places
were made ordered when the lint landed: `PrintC` combines the source comments of locals that
read through one declaration in high-variable order (`crates/unlace-emit/src/p9_emit/printc/`);
`castobject` visits the frame offsets it narrows in offset order, since each one rewrites the
frame hints the next one checks (`crates/unlace-bandb-base/src/p6_variables/castobject.rs`);
the wide-join evidence takes an earlier view's entries in key order, so its shared cache fills the
same way each run (`crates/unlace-bandb-core/src/p4_calls/bejoin/evidence.rs`); and the
PLT-stub walk files the rows of chains still open at the end of a body in address order
(`crates/unlace-analysis/src/listing/pltstub.rs`).

## 0.3 The IR substrate

Code-type identity distinguishes indirect value parameters from ordinary
pointers even when their lowered types and ABI storage coincide. Interning
must preserve that distinction so declaration order cannot change a call's
source-level argument contract.

When `TransformManager` materializes a lane of an existing varnode, storage
addresses follow the target's byte order, but consumption masks always follow
bit significance. `create_var_replacement` preserves the lane's original
least-significant-byte offset before computing its big-endian storage address,
and passes that preserved offset to `transfer_varnode_properties`. Using the
address offset here would swap the masks of a register pair and allow live
pointer, loop-bound or floating point values to be replaced with zero. This
applies to integer and FPU lanes.

Before `TransformManager` materializes anything,
`crates/unlace-middle/src/substrate/transform.rs (check_free_fanout)`
refuses a transform that would give a free varnode it creates more than one
reader: an undefined temporary or a lane of a varnode that is not an input.
That is the condition `Varnode::addDescend` rejects, and the upstream code only
meets it in `placeInputs`, after `removeOld` and `transformInputVarnodes` have
already destroyed ops and varnodes. Failing first keeps a refused transform free
of side effects, so the rules that treat a failed apply as "no change"
(`RuleSplitFlow`, `RuleSubfloatConvert`) leave the function as it was. A lane of
an input stays allowed, since it becomes an input itself, and so does a
constant, since `opSetInput` gives every reader after the first its own copy
(a lane-split LOAD from a constant address reads its base pointer twice).
`ActionLaneDivide` runs the same check once a trace succeeds and counts a
refusal as a failed trace (chapter 03).

Lookup-only hash maps keyed by engine ids and image addresses (values the
decompiler makes or reads from the binary, so they need speed rather than
collision resistance) hash with
`crates/unlace-middle/src/infra/fasthash.rs (FxHasher)`,
rustc's xor-multiply hash, instead of the standard library's SipHash. They
are the per-function storage-source, call-transport and storage-write maps of
`Funcdata` (three lookups for every deleted varnode), the region graph's
depth-first visit sets, and the visited sets and memos of the callee vote,
element-pointer, float-register, caller-pointer, partial-global-load,
index-alias and storage-home walks. None of them is iterated in an order that
reaches the output (with SipHash that order already differed between runs), so
the fixed hash changes no result. SipHash cost about 5% of a decompile's
instructions on these maps; the xor-multiply hash costs a small fraction of
that.

Partition lookup in `crates/unlace-base/src/partmap.rs
(PartMap::get_value_mut)` returns the value at the greatest split point no
larger than the query, or the default value before the first split. Mutable
lookup handles the default interval first, then borrows the preceding tree
entry directly. It neither clones the split key nor creates split points.

Opcode-name lookup in `crates/unlace-num/src/opcodes.rs` searches the
existing name-index table and returns immediately on an exact match. Lookup
is case-sensitive, retains the SLEIGH aliases, skips `BLANK`, and rejects
`UNUSED1` when converting a matched index to an opcode. Enum values and wire
names are unchanged.

Complement lookup returns the complementary opcode and writes whether its
inputs must be swapped. An opcode with no defined complement returns
`CPUI_MAX` without changing the caller's reordering flag.

Integer bit queries in `crates/unlace-base/src/address.rs` use Rust's
primitive bit operations. Least- and most-significant-set-bit queries return
`-1` for zero; population count returns zero and leading-zero count returns 64.
The 128-bit operations in
`crates/unlace-num/src/multiprecision.rs` convert little-endian limb
pairs to native `u128` values for unsigned comparisons, wrapping addition and
subtraction, and division. Division retains its 64-bit and smaller-numerator
shortcuts. A zero divisor still panics when the numerator fits in 64 bits and
returns the existing low-level error for a wider numerator, without modifying
the result arrays.

Floating-point constant evaluation uses `crates/unlace-num/src/float.rs`
(`FloatFormat`). (unlace) Besides upstream's IEEE binary32 and binary64 defaults,
`Translate::set_default_float_formats` registers binary16 (2 bytes: 5 exponent
bits, bias 15, 10 fraction bits), so the half-precision p-code of AArch64 FP16
and RISC-V Zfh is typed, folded and printed as float: the `float2` core type,
spelled `_Float16` in C, with `f16`-suffixed constants. Before, a 2-byte
`FLOAT_*` result had no format, printed as `undefined2`, and its constants as
`FLOAT_UNKNOWN`. Finite arithmetic uses host `f64`; NaN payloads are canonical.
Square root, ceiling, floor, and rounding preserve an input NaN's sign;
negation flips it and absolute value clears it. Binary arithmetic takes the
first NaN operand's sign in p-code input order. Operations on non-NaN inputs
that produce NaN use the negative quiet encoding pinned by the x86 golden
oracle. This policy is explicit because Rust arithmetic does not guarantee a
NaN result's sign, even across optimization levels of the same compiler.

The per-function IR is one container, `Funcdata`
(`crates/unlace-middle/src/substrate/funcdata.rs (Funcdata)`), owning
slotmap arenas keyed by three generational id newtypes — `VarnodeId`, `OpId`,
`BlockId` (`crates/unlace-middle/src/substrate/context.rs`). Where the
C++ original links objects with raw pointers, unlace links them with arena keys: a
stale handle is a caught lookup failure, not a use-after-free. The arenas are the
varnode bank (`crates/unlace-middle/src/substrate/varnode.rs
(VarnodeBank)` — storage-sorted def/free/input trees), the op bank
(`crates/unlace-middle/src/substrate/op.rs (PcodeOpBank)` — a
`SeqNum`-keyed optree, whose stable key order is what lets a rule-pool cursor
survive op deletion, §0.6, and which counts its own insertions and removals in an
*epoch* so a holder of cached successor ids can tell in O(1) whether the tree
still orders the way it did — `crates/unlace-middle/src/substrate/op.rs
(optree_epoch, ops_after_seq)`), and **two** block graphs
(`crates/unlace-middle/src/substrate/block.rs (BlockGraph)`): `bblocks`,
the CFG, and `sblocks`, the structuring tree — physically distinct, seeded as a
`BlockCopy` mirror of the CFG when structuring begins
(`crates/unlace-middle/src/substrate/funcdata.rs (seed_sblocks_copy)`).

Basic-block operation orders remain strictly increasing along the intrusive
operation list. Insertion uses `before + (after - before) / 2`, so odd endpoints
cannot round the new order down onto the predecessor, including near the
unsigned maximum. This preserves distinct positions for variable-cover and
operation-order comparisons. When no integer lies between the neighbors, the
whole block is renumbered
(`crates/unlace-middle/src/substrate/funcdata.rs (bb_set_order)`). An
insertion between two operations spreads the block over the full order space; an
append at the block's end spreads it over the lower half only. Appends approach
the top of the space by halving the remaining gap, so a block renumbered to end
near the maximum would run out of room again within a few dozen appends, and
building a block of tens of thousands of operations would renumber it thousands
of times. With the upper half free, a renumber is followed by roughly 280
appends before the next one. That alone still renumbers a growing block once
per 280 operations, which is quadratic work in a long straight-line block: a
30,000-instruction block took minutes to build. So an append steps by the
smaller of the fixed gap (`0x1000000`) and the order space divided by the
block's operation count. Blocks of up to 255 operations step exactly as
before; a longer block's gap shrinks as it grows, a renumber then leaves room
for about as many appends as the block already holds, and the renumbers of a
block grow with the logarithm of its length.

Deleting a varnode through `Funcdata::delete_varnode` first checks the bank's
deletion precondition: the node must have neither a defining operation nor any
readers. A rejected deletion leaves the node, both bank indexes, HighVariable
membership, and storage-source metadata unchanged. Once eligible, the node is
detached from its HighVariable while its location is still available; an empty
HighVariable is erased, followed by the node and its storage-source metadata.

The Varnode and op banks' `get` and `get_mut` accessors are inlineable, exposing
repeated accesses to the optimizer without changing their lookup contract.
Bounds checks and full-id comparisons remain enabled in release and debug builds;
stale and null ids still return `None`. Retired PcodeOps remain accessible until
the bank is cleared. The checked arena
(`crates/unlace-middle/src/substrate/checkedarena.rs`) stores each
value in a slot followed by a 64-bit key word. An occupied slot's word is the full
FFI encoding of its live id, so a lookup checks the slot index against the slot
count and compares that one word. The word sits directly after the value's last
fields, which for Varnode and PcodeOp currently include their flag words, so the check
normally reads a cache line the caller touches anyway; there is no separate key
array. A vacant slot's word holds an even version and the index of the next free slot,
which never names the slot itself, and the sentinel slot's word is zero, which no
id encodes, so a checked id cannot match a vacancy. Allocation, free-list order,
version increments and clearing order replicate `slotmap::SlotMap`, so every id is
unchanged, and these two slot types keep SlotMap's slot size.
The record getters `PcodeOp::code` and
`Varnode::has_no_descend` are inlineable as well; `code` still panics if the
opcode has not been assigned.

Registering an input varnode also applies the prototype's saved-register and
return-address effects. This is unconditional registration behavior, not a
separate feature gate; `funcdata_varnode.rs (apply_input_effect_marking)` uses
the canonical `fspec.rs (effect_type)` values rather than maintaining copies.

The varnode bank maintains a location tree for all Varnodes and a definition
tree for inputs and written Varnodes. Free Varnodes have identical relative
order in both indexes: address, size, then creation index. Definition iteration
therefore appends a filtered location-tree view for the free class instead of
inserting and erasing a duplicate definition entry. Free definition bounds are
translated to location bounds with the same inclusion or exclusion; ranges
ending in the input or written class never traverse that view
(`crates/unlace-middle/src/substrate/varnode.rs (iter_free_def)`).
Creation inserts a free node only in the location tree. Becoming input or written
adds its definition entry; becoming free removes that entry and rekeys its
location entry. Destroying a free node removes only its location entry. Both
logical orders retain the same ids and comparator semantics. Immediate teardown
(`crates/unlace-middle/src/substrate/funcdata_varnode.rs (destroy_varnode)`)
clears the definition and class flags without reinserting a temporary free entry.
High-variable and descendant cleanup read nodes by id, then destruction erases
the retained indexed snapshot; no location or definition query runs in between
(`crates/unlace-middle/src/substrate/varnode.rs (make_free_for_destroy)`).

The keys (`crates/unlace-middle/src/substrate/varnode.rs (LocKey, DefKey)`)
store integer ordering fields rather than `Address` or `SeqNum` objects. Sentinel
rank and signed space index share a packed prefix, followed by the offset;
flipping the index's sign bit preserves signed order within each rank. The
input/written/free wrap ordering is computed once when a key is constructed,
including the combined input-and-written mask. Location keys also pack signed
size, sign-biased, and the preordered class into a single unsigned prefix.
One comparison therefore retains the original size-then-class ordering,
including negative sizes and extreme range bounds. Converting a location key
to a definition key restores the signed size and class without consulting the
live Varnode.
Storage address and size are immutable within a Varnode. Changing its input,
written, or free class therefore reuses those fields from the old snapshot and
replaces only the class and sequence payload, avoiding another address-space
lookup (`crates/unlace-middle/src/substrate/varnode.rs (LocKey::with_class)`).
Creation constructs the key directly from the allocation's address, size,
creation index, and optional definition; its free or written class is already
known. A newly allocated node does not need a separate general key reconstruction.
Written keys retain SeqNum's uniq-only equality check before comparing PC and
time; free keys use the same uniq slot for their creation index. Each Varnode
caches one location snapshot, from which definition keys are copied, so removals
use the indexed state even if other Varnode flags have changed. Insertion takes
a single location-tree descent (`crates/unlace-middle/src/substrate/varnode.rs
(VarnodeBank::xref)`): the equivalent-node lookup and insertion share one search,
and the subsequent `insert` flag is outside the key's input/written mask.

A Varnode keeps no copy of its defining op's `SeqNum`: the definition order the
trees sort on is already in its location snapshot, and a Varnode that becomes an
input is free at that moment, so its input key takes the null sequence
(`crates/unlace-middle/src/substrate/varnode.rs (VarnodeBank::set_input)`).
Every PcodeOp owns its `TypeOp`, and the op-code name in it borrows the
architecture's static name rather than copying it into a heap string for each op
(`crates/unlace-middle/src/substrate/context.rs (TypeOp)`). A big
function's banks hold millions of Varnodes and ops at once, retired ops included
(heritage's placeholders and guards in serde-hkx 0.7.3's `hkxc.exe`, `0x1406198f0`,
put 10.8 million Varnodes and 4.3 million ops in the arenas in one pass), so these
are 32 bytes off every Varnode slot (264 to 232) and one allocation off every op.

A Varnode created without a data-type has the unnamed unknown base of its size
(`Datatype::is_unknown_placeholder`), and it allocates that 168-byte skeleton the
first time its type is read, not when it is created
(`crates/unlace-middle/src/substrate/varnode.rs (unknown_skeleton)`).
Most such Varnodes are retyped before anything reads the skeleton, or are never
read at all, like the iop annotations of call guards; nonzero-mask propagation,
which visits every Varnode before type inference, reads an input's type only when
it is type-locked (`crates/unlace-middle/src/substrate/funcdata_varnode.rs
(Funcdata::calc_nz_mask)`). Each skeleton still belongs
to exactly one Varnode: merging and retyping compare types by identity, so
sharing one skeleton per size would let two unrelated unknown-typed variables
compare equal and merge. In libpython3.11's `0x3b72c0` the guards' outputs and
annotations held 1.9 GB of skeletons at the first full heritage pass.

Read-only block queries walk the stored Varnode descendants without copying
them. Common-subexpression lookup returns the first eligible equal op in that
sequence; earliest-use lookup instead compares block-local op order. The common
subexpression query still checks its op, Varnode and optional cutoff before
walking descendants, including when the descendant list is empty.

Nonzero-mask propagation appends descendants directly to its local worklist
after updating the output mask. Stored descendant order and duplicate reads
are preserved; iterating the successors does not mutate the IR. The initial
alive-op snapshot remains because the depth-first walk updates op marks.

Every cross-arena mutation routes through `Funcdata` — Rust cannot hold two
`&mut` arenas through a method on one of them, so the op-in-block primitives the
C++ splits between `Funcdata` and `BlockBasic` are all `Funcdata` methods here
(`crates/unlace-middle/src/substrate/funcdata.rs (bb_insert_op,
bb_remove_op)`).

Call/store membership and operation positions carry a per-function revision
(`Funcdata::affecting_ops_revision`). Moving or removing a call/store, changing
its opcode, renumbering operations, mutating the basic-block graph, or changing
the call-specification list advances it. Chapter 06's intersection cache checks
this revision before reusing its saved call/store positions or crossing verdicts;
the merge engine can be temporarily borrowed out of the function while these
mutations occur, so invalidation is checked on the next query.

**Phi arity tracks in-degree, and the marker run is not a place to look it up.**
A basic block's MULTIEQUALs carry one input per in-edge, in edge order, so CFG
surgery that severs an edge must drop the matching slot from every phi in the
target — `crates/unlace-middle/src/substrate/funcdata_block.rs
(branch_remove_internal, block_remove_internal)`. Both scan the target's whole op
list for the opcode rather than walking the leading run of markers and stopping at
the first op that is not one, because that run is not stable: a phi can be
rewritten into an ordinary op **in place**, keeping its position among the markers
— `op_zero_multi` turns a 1-input MULTIEQUAL into a COPY, and the stack-pointer
solve rewrites a solved phi into an `INT_ADD`
(`crates/unlace-bandb-core/src/p6_variables/coreaction_stackptr.rs
(analyze_extra_pop)`). A resync that stopped there would leave the phis behind it
claiming an edge the block no longer has, and the next pass to index a phi slot as
an in-edge — `descend2_undef`, reached from the unreachable-block sweep — would
read past the end of the edge list.

**The impl map.** `Funcdata` is one struct whose `impl` blocks are split by the
phase that owns the mutation — the split is itself the documentation of which
phase mutates what (`crates/unlace-middle/src/substrate/funcdata.rs`,
module docs):

| impl block | owns |
|---|---|
| `crates/unlace-middle/src/substrate/funcdata.rs` | construction, arenas, flags, `clear` |
| `crates/unlace-middle/src/substrate/funcdata_op.rs` | op creation/mutation primitives |
| `crates/unlace-middle/src/substrate/funcdata_varnode.rs` | varnode creation/lookup primitives |
| `crates/unlace-middle/src/substrate/funcdata_block.rs` | CFG surgery + the jump-table drivers |
| `crates/unlace-middle/src/substrate/funcdata_encode.rs`, `crates/unlace-middle/src/substrate/funcdata_printraw.rs` | marshaling, raw printing |
| `crates/unlace-bandb-core/src/p5_types/funcdata_resolveflow.rs` | flow resolution (P2) |
| `crates/unlace-bandb-base/src/p5_types/funcdata_union.rs` | union facet resolution (P5) |
| `crates/unlace-bandb-core/src/p6_variables/funcdata_facing.rs`, `crates/unlace-middle/src/substrate/funcdata_merge.rs`, `crates/unlace-bandb-core/src/p6_variables/funcdata_spacebase.rs` | variable/merge/stack tiers (P6) |
| `crates/unlace-emit/src/p9_emit/coreaction_casts.rs` | cast insertion hooks (P9) |

**Data types are shared IR, not per-function state.** The type factory
(`crates/unlace-middle/src/substrate/dtype.rs (TypeFactoryImpl)`) is one
`Rc` owned by the engine and shared into every per-function handle
(`crates/unlace-middle/src/infra/architecture.rs (build_arch_handle)`),
so a type interned while decompiling one function — or committed by a prototype
lock — is the same object every later function resolves. Chapter 05 owns the
lattice; here it only matters that `Datatype` handles cross function boundaries
and IR arenas do not.

The structural tier of the IR verifier is `crates/unlace-middle/src/substrate/irverify.rs
(verify_funcdata)`. It checks that the op, varnode and basic-block links agree: each output's
definition is its op, each input is among its varnode's descendants, each descendant reads the
varnode, and each basic block's op list is a chain whose length and tail match the block record.
It makes no dominance or definedness claim. Once heritage has run, `verify_dataflow` adds the dataflow
tier: every input of an op is a constant, an input, or defined by an op that dominates the reader (or comes
earlier in the same block), and a MULTIEQUAL input's definition dominates the predecessor on its edge. The
dominators are recomputed from the current edges, and only blocks reachable from the entry are checked.

The scheduler calls `verify_pass_output` after each pass that made a change, but only under the `irverify`
option (off by default; `ActionContext::irverify`, set in `run_pipeline`). The first failure becomes one header
warning naming the pass, and later passes go unchecked. The option changes no printed statement.

## 0.4 The knowledge plane (P0)

P0 is everything that outlives a function's IR — the plane a restart re-reads
and an agent writes:

- **The symbol database** (`crates/unlace-middle/src/p0_knowledge/database.rs
  (Database, Scope)`): symbols in a namespace-scoped hierarchy, mapped to storage
  by range-tree `SymbolEntry`s, plus the boolean property map (read-only /
  volatile paint). Populated by the loader-symbol read and the analysis commit
  (§0.1); queried by name, address, containment, or property, walking the scope
  chain exactly as the upstream `stack*` helpers do.
  A qualified symbol name is nested by splitting it on every `::`
  (`crates/unlace-middle/src/p0_knowledge/database.rs
  (find_create_scope_from_symbol_name)`), one Scope per component, and an **empty**
  component — `a::::b`, `::b` — cannot name a Scope: `attach_scope` rejects it.
  That rejection is raised while the loader symbols are being installed, i.e.
  inside the architecture build, so it does not cost one symbol — it escapes the
  build, and every command answers `could not build an architecture for <binary>:
  Non-global scope has empty name` and emits nothing. (Answering with the reason
  attached is what DIV-90 gave the subprocess surface, which until then replaced
  it with a fixed string — so this symptom, which `docs/options.md` publishes as
  the trigger for the repair, was unmatchable from the surface an
  agent is most likely driving.) Symbol-name bytes are attacker-controlled data
  that no header check
  validates, which makes that a denial-of-analysis primitive a hostile binary can
  buy for a few `.strtab` bytes. The repair
  (`crates/unlace-middle/src/p0_knowledge/symbolnamerepair.rs`) skips
  the degenerate component instead, so the symbol keeps the rest of its scope path
  and the load survives; only the empty component is treated as degenerate, since
  every other string names a Scope perfectly well however strange it looks.
  The scope path is not the only thing a name's bytes reach: the same string is
  printed into emitted C, and nothing on the way validates it.
  `symbolnamechars` (off|safe|ident, default safe;
  `crates/unlace-middle/src/p0_knowledge/symbolnamechars.rs`) is the
  character half of the same problem, and it sanitizes at the mint rather than at
  the printer for a reason that is about the control surface: `unlace decompile
  <name>`, the console's `load function` and the DB scope path all key on the
  string the symbol table holds, so a printer-side rewrite would put a name in
  the `.c` that cannot be handed back. Chapter 01 §1.1 states the byte-level
  behavior; here it only matters that the name in `prog.symbols`, in `unlace
  functions`, in the `.c`/`.h`/`.asm` export and in the Scope chain is ONE
  string, and that it is decided before the symbol reaches this database.
  The same split is also a **resource** seam, and a second gate bounds it.
  Nothing limited how many components a name could have, and a `Scope` is not
  cheap — a range list, three ordered maps, two strings and a per-address-space
  map table, about 1.5 KB resident — so one name bought one `Scope` per `::`
  without limit, and the interning key includes the parent, so even a repeated
  component name allocated a fresh `Scope` at every level. That made a symbol
  name a roughly 498-fold input-to-RSS amplifier: 600 KB of `.strtab` in a single
  name cost 292 MB, and the whole-binary path is quadratic in depth on top of
  that, so tens of kilobytes already bought a stall of tens of seconds.
  The scope bound (256 components, always on;
  `crates/unlace-middle/src/p0_knowledge/symbolnamebound.rs`) caps
  the scope-component count, and with it each component's length and the whole
  scope path's length. A name over a limit is **folded**, not truncated: the
  dropped run of components collapses into one synthetic component carrying a
  hash of the exact bytes it replaced, so two names that differed only inside the
  folded region still differ, and two symbols that share a scope path but differ
  in their base name still share the folded scope. The base name is never
  rewritten — it nests no `Scope`, so it was never the amplifier. The hash is
  written out in the module rather than taken from the standard library's default
  hasher, whose per-process seed would make the folded spelling differ between
  runs and turn every golden comparison into noise. The fold is applied
  identically on the **read** path
  (`crates/unlace-middle/src/p0_knowledge/database.rs
  (resolve_scope_from_symbol_name)`) and at the loader's own name list, and it is
  idempotent, so a symbol installed under a folded path is addressable by the name
  the binary spells *and* by the name the listing renders, and one spelling
  reaches every surface. The defaults are set from measurement, not from taste:
  over 1,683,515 demangled names — the repo fixtures, fourteen large C++ objects,
  nine rustc-built binaries, and the sixty largest system objects — the deepest
  `::` nesting is 21 (a Rust name; C++ never exceeds 6), and over the DWARF names
  of a rustc binary it is 79, because the DWARF path does not strip template
  arguments and every `::` inside `<…>` counts. The longest scope component is
  exactly 256 bytes, which is where rustc's own mangler truncates, and the longest
  name of all, 1,780 bytes, carries no `::` at all and so is not a scope path in
  the first place. The ceilings sit at 256, 1024 and 4096, three to four times
  above each, and the fold is therefore unreachable in practice; `off` restores
  the unbounded behavior exactly, for reproducing a report.
  The bound caps what **one name** costs, not what a symbol **table** costs.
  The amplifier is per-`Scope`, so the same `.strtab` bytes spent on many
  moderately deep names buy the same memory — 3,000 distinct 64-component names,
  1.9 MB of ELF, cost 343 MB with the gate on or off, since none of them reaches
  the ceiling and none of their scopes can be shared. Closing that needs a cap on
  the total `Scope` population, or a cheaper `Scope`; what this gate closes is
  the reported primitive, one name turning 600 KB of `.strtab` into 292 MB, and
  the quadratic whole-binary blowup that rode on it.
- **The Override store** (`crates/unlace-middle/src/p0_knowledge/overrides.rs
  (Override)`): per-function commands that override pipeline decisions — flow
  reclassification, direct-call redirects, prototype replacement, multistage
  jump-table requests, dead-code delays, forced gotos, and (unlace) per-call-site
  output type locks (`insert_output_typelock`, applied by the P5
  `sitetypelock` action — chapter 05). Its defining property is
  that it **survives `Funcdata::clear`**
  (`crates/unlace-middle/src/substrate/funcdata.rs (clear)` resets the
  arenas and analysis state but not the override store): a mid-pipeline pass that
  discovers a decision too late writes the correction here and requests a
  restart, and the restarted run reads it back (§0.7). Forced gotos are applied
  by `ActionForceGoto` (`blockrecovery` group, `p9_emit/coreaction_render.rs`),
  which marks each named branch edge as a goto through `Funcdata::force_goto`;
  with no forced goto on a function the action changes nothing.
- **The typed assertion facade** (`crates/unlace-middle/src/p0_knowledge/assert.rs
  (validate_assertion, Dispatch)`) (unlace): `kassert <phase> <subphase> …`
  validates a request against the phase registry, computes the *reported* minimal
  rewind scope, logs it, and routes it to whichever battle-tested store already
  implements it (Override, proto locks, retype/rename, an option). It adds a
  model over the stores, not a new mechanism.
- **The option surface** (`crates/unlace-middle/src/p0_knowledge/options.rs
  (OptionDatabase, UNLACE_OPTION_NAMES)`): upstream options dispatch by registered
  element id through `OptionDatabase::set`; the unlace-added options are an
  allowlisted name set routed to
  `crates/unlace-decomp/src/p0_knowledge/option_dispatch.rs
  (set_unlace_option)`, which writes the live flag the consuming pass reads.
  A migrated option is a type in its pass's module that implements `UnlaceOption`
  (`crates/unlace-middle/src/substrate/optionset.rs (UnlaceOption, OptionSet)`):
  its value lives in the engine's `unlace_options` set, indexed by a dense id the type
  takes on first use, and every per-function `ArchContext` carries a copy, so neither
  structure names the pass. A set built for the engine reads each option's shipped
  value (`UnlaceOption::shipped`) until the dispatch sets it; a bare `ArchContext`
  reads `UnlaceOption::unset`, the value its field initialiser held. An `on`/`off`
  option is declared with `unlace_flag!` (a `bool` newtype whose parse is the
  console's `on_or_off`); a type read by middle-band code (`jumptable`,
  `funcdata_block`) is declared in that module, so the core never names a pass.
  A pass's per-function side tables follow the same shape
  (`crates/unlace-middle/src/substrate/funcstate.rs (FuncState, FuncStates)`):
  the table is a type in the pass's module, `Funcdata` holds one slot per such type
  (created with `Default` on first use), and `Funcdata::clear` drops each slot whose
  `FuncState::KEEP_ACROSS_CLEAR` is false, so a restart starts those tables over
  exactly as resetting the old field did. Architecture-wide pass tables (call
  mechanisms, jump assists, segment operations) live in an
  `ArchStates` (`crates/unlace-middle/src/substrate/archstate.rs (ArchState, ArchStates)`):
  the pass installs its shared value on `Architecture` while the specs load (through a
  pass hook), and each per-function `ArchContext` holds a clone that shares it.
  Run-wide mutable pass ledgers live in an `ArchTables` on `Architecture`
  (`arch.unlace_tables.get::<T>()`), and the output-language printer is held as a
  `PrintHandle` (`crates/unlace-middle/src/substrate/printhandle.rs (PrintHandle)`),
  so the core drives the printer without naming the emit band; `printc::ArchPrintExt`
  lends the concrete C printer to the passes that render.
  The handler declaration generates both the dispatch and its name allowlist;
  adding a handler cannot leave those two out of sync. Catalog metadata remains
  independent, so `unlace catalog --check` compares the documented options against
  the implemented handlers. The machine-readable
  catalog rows — values, defaults, tier, symptoms, flip guidance — are generated
  into `crates/unlace-middle/src/p0_knowledge/phases.rs
  (SETTABLE_TABLE, emit_catalog_json)` from `crates/unlace-decomp/phases.toml`
  by `crates/unlace-middle/build.rs`. The build uses the TOML parser
  with a typed schema in `crates/unlace-middle/build/registry.rs`:
  row order is preserved, required fields have explicit types, and duplicate or
  unknown fields are rejected. Live mappings must supply all three fields or
  none. The rendered catalog is
  [docs/options.md](../options.md) and this spec never duplicates its metadata.
  Default CLI catalog discovery calls the static emitter in-process: no console
  subprocess, binary input or SLEIGH tree is needed. An explicit `--decomp-dbg`
  override, or a non-empty `UNLACE_DECOMP_DBG` when the flag is absent, selects the
  external console's catalog instead; a missing selected binary remains an error.
  Text and JSON retain the same rendering and tier filters on both routes.
  `--check` compares the selected catalog with this CLI build's registered handlers;
  `--markdown` always renders the local table. The compatibility flags `--engine`
  and `--sleighpath` do not themselves select the external route.
  The CLI parses catalog JSON with the standard JSON parser while preserving
  field order, duplicate keys, and number spellings for its existing renderers.
  Conversion is bounded to 128 nested containers and rejects malformed or trailing
  content. The parity command separately validates its baseline's required
  string-valued passing set: invalid records are errors, not empty expectations.
  CLI JSON rendering uses one traversal for compact, indented and sorted output
  (`crates/unlace-cli/src/jsonfmt/writer.rs`). Numeric tokens retain
  their original spelling; string escaping remains ASCII-safe, including UTF-16
  surrogate pairs for non-BMP characters. Unsorted objects borrow their stored
  field order directly. Sorted output orders borrowed field references stably,
  preserving duplicate-key order, and applies the same policy to nested objects.
- **Modes (option presets)** (unlace)
  (`crates/unlace-middle/src/p0_knowledge/modes.rs (MODE_TABLE, mode_overrides)`,
  applied by `crates/unlace-middle/src/infra/architecture.rs (apply_mode)`):
  a *mode* is a named, ordered list of `(option, value)` overrides layered over the
  shipped defaults — a P0 pipeline-variant preset over the option surface, **not** a
  `[[settable]]` row (it references existing option names, so it never touches the
  catalog or its count/tier gates). Three concrete presets ship:
  **`reliable`** (the shipped defaults, an empty-override alias),
  **`aggressive`** (every off-by-default recovery/analysis pass on, except
  `dwarf_lines`, which annotates rather than recovers and would bury a `-g`
  binary's body in `/* src.c:NNN */` comments; the exclusion list is enforced by an invariant test in
  `crates/unlace-middle/src/p0_knowledge/modes.rs`, so a default-off
  option is either in the preset or listed there with its reason),
  and **`fast`** (`listing`, `funcstart_patterns`, and `aif` off to avoid
  program-wide decode and speculative discovery, `ctypes` on). A fourth frontend
  policy, **`auto`**, resolves from the raw input length before the Architecture
  is built: `<500 KiB` selects `aggressive`, `500 KiB–<2 MiB` selects `reliable`,
  and `>=2 MiB` selects `fast`. `auto` also carries its own override list,
  applied before the selected preset's: `ctypes=on`, so the C spelling of the
  core types (chapter [09](09-emission.md) §9.2) does not change with input
  size.
  Size selects how much discovery and recovery a run can afford; spelling costs
  nothing and is not part of that trade. An explicit `--mode reliable` stays the
  catalog defaults. One function,
  `crates/unlace-middle/src/p0_knowledge/modes.rs (resolve_overrides_for_size)`,
  returns the concrete preset with the full ordered override list, and the CLI,
  the WASI/browser frontend and the ghidra-sim CLI oracle all apply it. File-based
  CLI commands use `auto` when `--mode` is omitted.
  The interactive console accepts concrete `mode <name>` presets but cannot
  apply unresolved `auto`, because an Architecture has no input-file metadata.
  Overrides are applied *before* the user's `--option` (last-write, so an
  explicit `--option` still wins). Discover with `unlace modes`; full membership
  and exact byte boundaries are in [docs/modes.md](../modes.md).
- **The restart log** (unlace)
  (`crates/unlace-middle/src/p0_knowledge/restartlog.rs (RestartLog)`):
  owned by the engine `Architecture` so it survives function clears; every
  restart trigger records *why* (§0.7). Observability only.
- **The DEX model** (unlace, `option dexmodel`)
  (`crates/unlace-middle/src/p0_knowledge/dex.rs (DexModel)`): the
  parsed DEX file a DEX image carries on its `Architecture` (one per file of an
  APK, each with the base it is mapped at), answering what the
  Dalvik spec leaves to the loading program, which in Ghidra is its Java side.
  It names the functions (`DexModel::functions`: `pkg::Class::method`, with
  `_<addr>` on each member of an overload set), gives each method's prototype
  (`DexModel::method_prototype`: `this` typed as the class under `__thiscall`
  for an instance method, the DEX parameter and return types otherwise), the
  `uponentry` register copies (chapter 03) and the `moveRangeToIV` copies
  (chapter 02), and the constant pool (`DexModel::record`, Ghidra's
  `ConstantPoolDex`): `cpool(object, index, tag)` resolves by its first two
  constant inputs to a method (a pointer to a code type with the method's
  prototype, whose `this` is an untyped `ref` as at upstream call sites), a
  field (a pointer to its type), a string literal, a class, an array length, an
  `instanceof` test or `super`. Static members are qualified by their class's
  simple name. Records and Java types are built on first use and cached, so a
  65,000-method file costs nothing until a function references a method. The
  DEX format reader is `crates/unlace-middle/src/p0_knowledge/dex/format.rs`;
  every offset in it is checked against the file. With the option off the
  per-function snapshot carries no model, so the constant pool is empty and the
  register payloads are not applied.
- The phase registry itself
  (`crates/unlace-middle/src/p0_knowledge/phases.rs (UnlacePhase)`):
  P0–P9 with Band-B membership (`UnlacePhase::in_band_b` — P3..P6), queryable at
  the console. The model behind it is [docs/phases.md](../phases.md).

**Effective defaults — the single narrative.** A knob's effective value is
layered, in order: (1) the engine default —
`crates/unlace-middle/src/infra/architecture.rs (reset_defaults_internal)`
is the *single source*, and the `default` column of
`crates/unlace-decomp/phases.toml` mirrors it (a hard-coded live-default assertion, `crates/unlace-middle/src/infra/architecture/tests.rs (unlace_anchor_flags_default_to_div_values)`, pins the engine defaults to the DIV values; the toml column mirrors them by convention); (2)
the file frontend's mode policy (`auto` when omitted) resolves to a concrete
preset, and load-time members plus explicit load-time options are exported
before bootstrap with last-write precedence; (3) per-program loader adjustments
made at bootstrap (e.g. `readonlypropagate` forced on for
MIPS so GOT-slot loads fold to import names,
`crates/unlace-console/src/engine.rs (bootstrap_from_object)`, and for
a DEX image, whose bytes cannot change at run time, so a switch payload's keys
fold to constants, `engine.rs (bootstrap_from_dex_bytes)`);
(4) driver surface injections (`listing`, non-x86-64
`funcstart_patterns`/`aif`, §0.2) for options the concrete preset did not name;
(5) `auto`'s own overrides (when the mode was omitted or `auto`), the concrete
mode's runtime overrides, then the user's `--option`/`kassert` lines (which
override the mode); and finally
(6) the per-function snapshot copy (§0.5), after which the value is frozen for that
function's drive.
Which defaults deliberately diverge from upstream, and the measurements behind
each flip, live in `docs/history.md`, not here.

## 0.5 The two Architecture types

There are two types named "architecture", and confusing them is the classic way
to ship a dead option.

The **engine god object**
(`crates/unlace-middle/src/infra/architecture.rs (Architecture)`) owns
everything program-wide: the SLEIGH translator, the symbol database, the option
and action databases, the user-op and injection libraries, the type factory, the
printer, the restart log, and the whole bag of tuning values.

The **per-function snapshot**
(`crates/unlace-middle/src/substrate/context.rs (ArchContext)`) is the
`glb` every `Funcdata` carries (`ArchHandle`, an `Rc<ArchContext>`): the
IR-boundary slice of the god object that passes and rules may reach while the
pipeline holds `&mut Funcdata`. It shares the engine's single address-space
manager, type factory, string manager, and loader by `Rc`, and *copies* the
scalar configuration — every tuning value and (unlace) every rule gate — plus
read-only snapshots of the global symbol scope, callee prototypes, and tracked
registers.

The global-symbol snapshot
(`crates/unlace-middle/src/substrate/context.rs (GlobalQuery)`) groups
mapped entries by address-space index once when it is built. Grouping is stable:
the encounter order of entries within one space is unchanged, preserving
`findContainer`'s first-match behavior for equal-size overlaps and its
use-point selection. Within each space, an offset interval index restricts
container candidates to entries whose first offset is at or below the query
start and whose last offset reaches the query end. The final reduction still
uses stable encounter order for equal-size entries, preserves the effect of the
exact-size early break, and applies the original use-point validity test.
Property, naming, container, and callee lookups first isolate the requested
space, so register, stack, and other non-global varnodes do not scan mappings
from unrelated spaces.

The copy happens in exactly one place:
`crates/unlace-middle/src/infra/architecture.rs (build_arch_handle)`,
called from `(Architecture::new_funcdata)` when a function's `Funcdata` is
built. Two consequences:

- **The flag-copy hazard** (unlace). A gate a rule reads through the per-function
  handle (`data.get_arch().<flag>`) exists twice — on the god object (where
  `option`/`kassert` writes it) and on `ArchContext` (where the rule reads it).
  If `build_arch_handle` does not copy it, the rule silently reads the
  `ArchContext` constructor default (`crates/unlace-middle/src/substrate/context.rs
  (ArchContext::new_shared)`) — deliberately `false` for the unlace rule gates, so
  hand-built fixtures keep gated rules inert — regardless of what the option
  surface wrote. The symptom is an option that parses, is confirmed, appears in
  the catalog — and changes nothing. Every new per-function-consumed flag must be threaded
  through `build_arch_handle`.
- **Snapshot timing.** The handle is built once per `Funcdata` and kept for that
  function's whole drive, including restarts (the restart re-flow clears and
  reuses the same `Funcdata`, `crates/unlace-decomp/src/infra/decompile_drive.rs
  (refollow_flow)`). Options must therefore be in effect before the function is
  built — which the console guarantees by rebuilding a fresh `Funcdata` on every
  `decompile` command, *except* when `decompile` adopts the IR `load function`
  already followed (§0.8), and that adoption is refused the moment any command at
  all — an `option` among them — has run since the load.

(unlace) The tracked-register snapshot is the context database's track base plus the
loader's register seeds for the entry being built
(`crates/unlace-middle/src/infra/architecture.rs (Architecture::loader_entry_tracks)`,
today only the PowerPC64 ELFv1 TOC of §1.3). The seeds are merged into that one
entry's snapshot at this copy rather than written into the track base at load, so a
`set track` issued at any point before the build stays visible, and a register the
live track base already pins at the entry keeps the user's value while the other
seeds are added.

Two of those snapshots — the global-symbol query and the callee-prototype list —
are whole-database derivations, so re-deriving them once per function dominates
per-function cost as soon as the symbol table is large. On an 18 MB Windows PE
with 73,366 mapped globals each pair costs about 25 ms to build and 12 ms to free,
flat in the size of the function being decompiled, and the symbol table it reads
does not move once for the whole run. Both are pure functions of the symbol
database (`crates/unlace-middle/src/p0_knowledge/database.rs (Database)`),
so `build_arch_handle` derives them at most once per state of that database and
hands every `Funcdata` a shared `Rc` to the same pair, keyed on a monotone
mutation generation the database bumps in every one of its `&mut self` entry
points (`crates/unlace-middle/src/p0_knowledge/database.rs
(unlace_generation)`). A mutation between two function builds — a `map addr`, a
rename, a recovered prototype — moves the generation and both snapshots are
rebuilt on the next build, so what a `Funcdata` sees is still the database as of
its own build and the emitted C does not move.

The reuse is only as sound as that bump, which is why the generation is not
maintained by hand at the call sites that matter: a unit test re-reads the
database source and fails if any `&mut self` method does not open with the bump,
if an `impl Database` block is written in a form that scan cannot enter, or if
interior mutability appears in the database's own types (which would let a
mutation past a `&mut self` scan unseen). `UNLACE_NO_SYMBOL_SNAPSHOT_CACHE`
re-derives both snapshots on every handle, so the memoized and re-derived paths
can be compared on any binary.

## 0.6 The schedule

The pipeline's execution order is not the folder order. Every per-function run
executes a single declarative pass tree, `universal_sched`
(`crates/unlace-decomp/src/infra/universalaction.rs (universal_sched)`,
based on upstream `ActionDatabase::universalAction`, with unlace-specific passes).
The tree is built
once per engine as `SchedNode` values (Action leaf / Pool of rules / Group /
RestartGroup), *filtered* by the root variant's enabled group list
(`crates/unlace-middle/src/infra/action.rs (build_default_groups,
ActionDatabase::set_current)`), and *materialized* into engine objects. Six root
variants exist — `decompile` (34 groups: everything), `jumptable` (12 groups:
only what a reduced flow analysis needs — the switch-recovery sub-decompilation
of §2.3 runs under it), `normalize`, `paramid`, `register`, `firstpass`. A
variant is a filter over the same tree, not a separate pipeline, which is what
makes reduced sub-queries cheap.

The shape, outermost-in: a RestartGroup wraps setup passes (constant-base,
default params, extrapop, prototype seeding, function linking), then
**fullloop**, a repeat-group that iterates until no member reports change. Inside
it, **mainloop** repeats the core sequence: unreachable-block and
varnode-property maintenance, (angr) lowered-switch installation, **heritage**
(SSA construction, §3.1), the prototype phalanx (param-double, direct-write,
active-param, return recovery, local restriction — §4), **dead-code
elimination**, spacebase and non-zero-mask analysis, **type inference** (§5),
varnode restructuring, and then **stackstall**, itself a repeat-group whose heart
is the `oppool1` rule pool — the opcode-indexed worklist of simplification rules
(141 registered in the default tree, plus per-architecture extras) that fires to
a local fixpoint — followed by lane division, CSE, shadow-var elimination, deindirection, and
stack-pointer flow. Mainloop's tail runs redundant-branch removal, block
structuring, constant-pointer recovery, the 5-rule `oppool2` (pointer-arithmetic
forms), determined-branch pruning, node joining, and conditional-execution/
conditional-constant analysis. Phases 3–6 therefore do not run as a sequence:
they co-evolve inside mainloop until mutual quiescence — the Band-B fixpoint
(`crates/unlace-middle/src/p0_knowledge/phases.rs
(UnlacePhase::in_band_b)`). Fullloop's own tail (likely-trash, switch
normalization, (angr) lowered-switch detection and stack-guard stripping, return
splitting and the (angr) return-duplication family, unjustified params, active
return) runs between mainloop convergences.

Only after fullloop exits do the one-shot tails run: the 22-rule cleanup pool,
the merge phalanx (§6), prototype fixation, naming and casts (§9), final
structuring, and (angr) the goto-quality passes (§8.3). A pass that discovers it
has invalidated earlier work does not edit backwards; it requests a restart by
setting the restart-pending flag, having first persisted its lesson into the
knowledge plane (§0.7).

**The `ptrsubcharconstant` cleanup rule (RulePtrsubCharConstant, ruleaction.cc:7375).** Registered in the cleanup pool on every run, it fires on a PTRSUB whose base reads as a pointer to a spacebase and whose offset is a constant. Four facts must hold: the output reads as a pointer to a char-printable type (`vn_type_def_facing`), the target address is read-only at the op's address in the global scope, and the string manager decodes a string there. A stack-frame spacebase declines, because its scope is function-local and this port does not query it. When the guards pass, the PTRSUB's output is folded to a typed constant: each descendant PTRADD with a constant index becomes a COPY of the constant plus its scaled index, and the PTRSUB is destroyed when every descendant folded, otherwise it remains as a COPY of a typed constant. This is a strict parity fix with no option, so it changes the output of any function whose char-pointer constant the rule fires on.

**The restart machinery, as actually implemented** (unlace): the in-tree
RestartGroup (`crates/unlace-middle/src/infra/action.rs
(ActionRestartGroup::apply)`, budget `max = 1`) cannot re-follow flow — the
action loop carries only the IR-boundary handle, not the SLEIGH translator — so
it hands every restart up (`ActionContext::reflow_requested`) to the outer drive,
`crates/unlace-decomp/src/infra/decompile_drive.rs (run_pipeline)`,
which owns `&mut Architecture`: it clears the function (`Funcdata::clear` — the
Override store survives) and the analysis warnings the previous pass raised for it
(`refollow_flow`, upstream `Architecture::clearAnalysis` clearing
`Comment::warning|Comment::warningheader`, both those already published and those
still buffered on the `Funcdata`), re-follows flow, and re-performs the root,
bounded at 8 cross-flow restarts (`MAX_REFLOW`); past the budget it keeps the last
analyzed IR rather than failing. Clearing the warnings is what keeps a comment from
describing a pass that was thrown away: a `funcboundflow` truncation at a call the
restart now knows does not return, or a `branch-flip` on a guard the re-run did not
flip. Restarts are refused outright during jump-table recovery
(`is_jumptable_recovery_on`, same `apply`). The relocation is behavioral
plumbing, not semantics: trigger, clear, re-read-P0, re-run are the upstream
restart contract.

Two engine details are output-affecting and deliberately preserved
(`crates/unlace-middle/src/infra/action.rs`): `Action::perform` is a
resumable status machine (an action with `rule_repeatapply` loops until its
change count stops rising; `rule_onceperfunc` latches done), and
`ActionPool::process_op` walks each op's per-opcode rule list *resetting the walk
to index 0 whenever a rule changes the op's opcode* — rules observe each other's
effects mid-op, and the reset order is part of the observable output. The C++
cursor is a map iterator whose `++` is O(1); unlace models it as the last consumed
`SeqNum` (so it survives the op's own deletion) and reads a short *run* of
successors per tree descent rather than one search per op, discarding the run
whenever the optree epoch above moves — any op created or destroyed by anything
other than the pool's own consumption of the op it just left. The visit order is
the search's, one buffered value at a time.

The `decompile` listing is checked byte-for-byte against a maintained unlace
schedule snapshot, including its added passes, flags, numbering and separators.
It is not an independent C++ oracle. The tests separately pin pass presence and
adjacency, root-filter behavior and the empty `UNPORTED_ALLOWLIST`
(`crates/unlace-decomp/src/infra/universalaction.rs`). Snapshot changes
require an intentional schedule change; matching it alone does not prove
decompilation parity, which remains covered by the output regression suites.

**Embedder hooks** (unlace). Code that links the engine can extend the default
tree without replacing it, through a registry on the `Architecture`
(`crates/unlace-decomp/src/infra/hooks.rs (HookRegistry)`,
reached by `crates/unlace-middle/src/infra/architecture.rs
(Architecture::add_rule, Architecture::on_phase)`). There is no option for it.
`add_rule(after_group, state, rule)` puts a rule directly
behind the last rule of `after_group`, in the first pool in schedule order
(`oppool1`, `oppool2`, cleanup) that holds a rule of that group; rules added to
the same group keep their registration order. `hooks.rs (rule_groups)` lists
the groups with the pool each resolves to; `typerecovery` has rules in both
`oppool1` and `oppool2` and resolves to the first, so `stackvars` is the only
group that reaches `oppool2`. The rule's own group, from its
`RuleState`, decides which root variants keep it, as for every built-in rule.
Its name is its own: a rule is addressed by its name (`option togglerule`, a
breakpoint), so a registration under the name of a built-in rule
(`hooks.rs (rule_names)`) or of a rule registered before is an error.
`on_phase(phase, callback)` runs a callback with the function at one fixed
schedule point per phase: P2 after `start`, when the ops are lifted and the CFG
is built; P3, P4 and P5 together, in that order, after fullloop reaches its
fixed point, because Band B has no boundary between them; P6 after `copymarker`,
when the HighVariables are merged; P7 after the final `blockstructure`; P8 after
the last structure pass, before `prototypewarnings`. P1 ends before a function
exists and P9 is the printer, so neither has a point in the tree and
registering for them is an error. Each point is a leaf action
(`phasehook_p2` … `phasehook_p8`) in the group of its neighbours (`base`,
`merge`, `blockrecovery`), so a root variant that does not run a phase does not
run its callbacks; a jump-table recovery partial runs none, and a restart runs
them again, on the function the restart rebuilt. A registration rebuilds the
universal tree and derives the current root again: group lists survive, but
breakpoints and disabled rules set on the old roots do not, so hooks are
registered before those. With nothing registered the schedule holds no extra
row and no extra leaf, and the tree, its listing and the output are the ones
described above.

What a callback may change follows from where its point sits, and nothing checks
it. At the P2 point the function is not in SSA form and the whole tree still
runs, so a change to an op's opcode or inputs is simplified like lifted code.
At the P3–P5 point fullloop has finished: a data-flow change is not simplified
again, an op it leaves unread stays and prints (dead-code elimination is a
mainloop member), and a Varnode it creates gets no inferred type. From the P6
point on, the HighVariables, their covers and then the block structure are
computed from the data flow, so a change there leaves them stale; those points
are for reading. No point allows a change to control flow, which only a restart
follows again.

The `unlace` crate exposes the registry to a library user as
`unlace::unstable::hooks`
(`crates/unlace/src/unstable/hooks.rs (Decompiler::with_rule)`), outside the crate's
stability promise. `with_rule` and `with_phase_hook` keep the rule and the
callback on the `Decompiler`, because a builder call drops the loaded program,
and register them on every load
(`crates/unlace-cli/src/embed.rs (load_with)`) as soon as the architecture is
built, before any option is applied. A registration the registry would refuse
(a group no pool holds, a name that is taken, a rule that does not clone for
its own group, a phase without a point) is refused by the builder call. That
module's documentation is the contract a rule and a callback run under.
`with_rules_file` adds the rules of a rewrite rule file the same way
(chapter 3, §3.2).

Flow-follow itself runs *before* the tree (the upstream `followFlow` →
`startProcessing` order), bounded by the P0 flow options — decode-error policy
`error_toomanyinstructions` and a 100000-instruction ceiling by default
(`crates/unlace-middle/src/infra/architecture.rs
(reset_defaults_internal)`), applied at
`crates/unlace-decomp/src/infra/decompile_drive.rs (follow_flow_on_fd)`.

**Where a run's time went** (unlace). The schedule can be asked to account for
itself: with `UNLACE_ACTION_PROF` set to a path, every `apply` call is timed and
the engine writes an exclusive-time table there
(`crates/unlace-middle/src/substrate/actionprof.rs`), rewritten each time
the outermost timing frame closes. A scope guard closes frames on both normal
return and panic unwind, so a caught action panic cannot strand the timing stack
or prevent later actions from publishing. Totals belong to the current thread;
threads and worker processes do not merge their tables when sharing an output
path. File-write failures remain non-fatal. Rendering borrows the accumulated
rows and sorts by descending exclusive time, then by name for ties.

With `UNLACE_TIMING` set (no path needed) the same table is collected and the CLI
prints it to stderr under a `unlace::timing per-action wall-clock` heading once the
command has finished (`crates/unlace-middle/src/substrate/actionprof.rs`,
`timing_report`; the `unlace` binary calls it from `crates/unlace-cli/src/lib.rs`).
It is per action, not per pass, and covers only the thread that ran the schedules:
worker threads and child processes are not merged in. Nothing is printed when no
action ran. Both variables only observe; the decompiled output is unchanged.
Time is exclusive — a group is charged only what it spends outside its children,
so the rows sum to the schedule's wall time and a container cannot hide a leaf —
and each row is keyed by the root variant it ran under, which is what separates a
function's own `decompile` pass from the reduced `jumptable` pipeline running on
a partial clone beside it. The root label is set where the variant is selected
(`crates/unlace-middle/src/infra/action.rs
(ActionDatabase::set_current)`). This is a measuring instrument, not a decision
point: it changes nothing the engine emits, and with the variable unset it costs
one cached read per `apply`.

## 0.7 Feedback edges

The pipeline is a fixpoint machine wearing a pipeline's clothes. Beyond the
in-tree repeat groups (§0.6), these are the edges where a *later* phase dirties
an *earlier* phase's artifact, what each persists, and where each lives in unlace.
(The mechanism taxonomy — local fixpoint, staged re-entry, restart-with-hints,
reduced sub-query, knowledge-store re-run — derives from the 2026-06 stage-model
study summarized in `docs/history.md`; every row below is re-verified against the Rust.)

| Edge | Mechanism | Trigger | Survives / persisted where | unlace anchor |
|---|---|---|---|---|
| rule pools → themselves | local fixpoint | any rule fires; opcode change rewinds the per-op rule walk | — | `crates/unlace-middle/src/infra/action.rs (ActionPool::process_op)` |
| P2 → P2, jump-table recovery | reduced sub-query | `BRANCHIND` with unrecovered targets mid flow-follow | recovered table → `jumpvec`; the cloned partial is discarded | `crates/unlace-decomp/src/infra/decompile_drive.rs (run_jumptable_pipeline)`, driven from `crates/unlace-lift/src/p2_lift/flow.rs (generate_ops_with_jumptables)` |
| Band B → P3/P2, dead-code delay | restart + persisted hint | a free varnode reappears at an already-heritaged address after dead code was removed | `Override::insert_deadcode_delay` (+1) in P0 | `crates/unlace-middle/src/p3_dataflow/heritage.rs (bump_deadcode_delay)`; suppressed during jump-table recovery (the `is_jumptable_recovery_on` guards at its call sites) |
| P4 → Band B, late prototype | restart + persisted hint | a resolved indirect call's prototype cannot be merged in place (`late_restriction` fails) | `Override::insert_indirect_override` — the re-flow rebuilds the CALLIND as a direct CALL | `crates/unlace-middle/src/p4_calls/fspec.rs (FuncCallSpecs::deindirect, FuncCallSpecs::force_set)` |
| (angr) P2 → P2, lowered switch | detect-then-restart, two halves | a comparison cascade recognized as a compiler-lowered switch after simplification | the recovered cascade record, in a store shared by both halves | detect in fullloop writes + requests restart, install in mainloop (before heritage) reads on the restarted run — `crates/unlace-lift/src/p2_lift/loweredswitch.rs (ActionLowerSwitchDetect, ActionLowerSwitchInstall)` |
| P5 → P2, determined branch | in-loop re-entry | constant folding decides a conditional branch, removing a CFG edge | the simplified ops themselves | `crates/unlace-bandb/src/p3_dataflow/coreaction_early.rs (ActionDeterminedBranch)`, inside mainloop |
| (unlace/angr) P7/P8 structuring fallback | degraded re-run | the region structurer cannot collapse the graph to a single root | nothing; `sblocks` is re-seeded clean | `crates/unlace-structure/src/p8_structure/blockaction.rs (ActionBlockStructure)` falls back to `CollapseStructure` after `crates/unlace-structure/src/p8_structure/region_structurer.rs (run_region_structurer)` declines |
| P0 → everything, the outer loop | knowledge-store re-run | an operator/agent writes an assertion (`option`, `kassert`, override) and re-decompiles | the entire P0 store | `crates/unlace-middle/src/p0_knowledge/assert.rs (Dispatch)`; the console rebuilds the IR per `decompile`, re-seeding stashed facts — `crates/unlace-decomp/src/infra/decompile_drive.rs (decompile_func_full_with_override_dyn)` (§0.8 is when the rebuild is skipped) |

**Partly implemented in unlace**: the upstream jump-table *size-mismatch*
restart. When `matchModel` finds a flow-time table of one address whose late
model has more entries, unlace persists `Override::insert_multistage_jump` (with
the late model's targets) and restarts, at most once per jump
(`crates/unlace-middle/src/p2_lift/jumptable.rs (JumpTable::request_multistage)`;
§2.3 *Multistage recovery* has the guard and reach checks). Every other size
mismatch keeps the flow-recovered addresses and does not restart
(`crates/unlace-middle/src/p2_lift/jumptable.rs (JumpTable::match_model)`).

Mechanisms are mutually disabling by design: no restart, and no dead-code-delay
bump, fires inside the jump-table sub-decompilation — the sub-query must answer
its one question and be discarded, never mutate P0.

(unlace) Every restart trigger and suppressed trigger records its reason in the
engine-owned restart log
(`crates/unlace-middle/src/p0_knowledge/restartlog.rs (RestartLog)`),
because a function that silently decompiles twice is otherwise invisible.

## 0.8 One flow follow per decompile

The console has two commands that build IR for a function, and a `unlace decompile
<bin> <fn>` runs both: `load function <fn>` (or `load addr`), then `decompile`.
Upstream follows the flow once — C++ `IfcFuncload` follows it, and `IfcDecompile`
re-runs the action pipeline on *that* `Funcdata` after
`Architecture::clearAnalysis`. unlace's `decompile` instead builds a fresh
`Funcdata` and follows the flow again, because a decompile is seeded with facts
that `load function` never applied — and some of them are consumed AT FLOW TIME,
so re-seeding them onto an already-followed IR would be too late:

- `override prototype` call-site overrides, which `FlowInfo::build_call_specs`
  consumes as it builds the call specs, and every `parse line` prototype re-parked
  on its global `FunctionSymbol` before the drive (a callee prototype the follow
  resolves against). These two are the genuinely flow-time seeds.
- `override flow` facts, likewise consumed at flow time — but `load function`
  seeds these too, from the same store, so the two follows agree on them.
- `map address` symbols and DWARF stack locals, `type varnode %REG(pc)` usepoint
  symbols, `map hash` dynamic symbols, a `parse line extern` prototype for the
  function itself, and `map param` storage locks. The drive re-seeds all of these
  onto the `Funcdata` *after* the follow, so they do not require a re-follow —
  they are nonetheless required absent below, because "no facts at all" is the
  condition that is cheap to prove and impossible to get subtly wrong.

So the rebuild is *required* when a flow-time fact exists, and pure waste when no
fact exists at all — which is every plain `unlace decompile`. The waste is not
small: the second follow repeats the whole lift, the block build, and the
jump-table sub-decompilation (§0.7), which on a large switch-heavy function is the
single most expensive thing the run does.

`decompile` therefore **adopts** the loaded IR when it can prove the rebuild would
repeat the same follow
(`crates/unlace-console/src/ifacedecomp.rs (PristineFlow)`, consumed
through `crates/unlace-decomp/src/infra/decompile_drive.rs
(decompile_func_full_with_override_dyn_prefollowed)`). Two independent guards must
both hold:

- **Every seed above is empty**, flow-time or re-seeded alike. A flow-time seed
  present means the loaded IR was followed without it, so adopting would silently
  drop it; the re-seeded ones are held to the same bar deliberately, so the guard
  is one question ("did the console learn anything about this function?") rather
  than a per-seed judgement that a later seed could be forgotten from.
- **The architecture is configured as it was at the load.** A `Funcdata`
  snapshots the per-function flags into its ArchSeam handle when it is *built*
  (§0.5), so a flag flipped afterwards is invisible to it. Three things move
  between the load and the drive and therefore refuse adoption: `formatstring
  full`, which turns read-only propagation on around the drive so the printf
  format constant can be read (adopting there leaves `printf((char *)(dat_… + …),
  …)`, the format string unresolved); the watchdog's per-function budget, armed
  inside the drive; and ghidra mode's staged name/dynamic/prototype-model
  recommendations. A parked `formatstring static` override refuses adoption for
  its own function only, in the step itself: the override is consumed at flow
  time, so IR followed before the park does not carry the typing.
- **The `decompile` is the immediately next command.** `load function` records the
  console's command counter
  (`crates/unlace-console/src/interface.rs (IfaceStatus::command_seq)`)
  and `decompile` requires it to have advanced by exactly one, along with the same
  name, entry, declared extent and flow overrides. The counter is the whole
  invalidation story on purpose: an `option` that changes a flow-time decision, a
  `kassert`, a `map`, a second `load` — anything at all — advances it, so no
  command needs its own invalidation hook and none can be forgotten.

Adoption is a pure-performance seam: the adopted `Funcdata` is the one the rebuild
would have produced, so the emitted C is byte-identical either way, and
`crates/unlace-console/tests/verify_flowreuse.rs` asserts exactly that
(plus that the fast path is really taken, via `IfaceDecompData::adopted_flows`).
The one place the two paths differ is the failure arm: a drive that aborts
consumes the adopted IR, where the rebuild path left the loaded `Funcdata`
untouched for a following `print C`, so the error arm re-follows the recorded
name/entry/size/overrides to put it back.

## 0.9 Reading order

The folder taxonomy is the *artifact* order, not the execution order. Source
under `crates/unlace-decomp/src` is arranged as `substrate` (the IR
containers, §0.3), `infra` (scheduler, god object, drive — this chapter),
`p0_knowledge` (§0.4), and `p1_partition` … `p9_emit`, which map 1:1 onto
chapters 01–09 of this spec; the program-preparation tier is
`crates/unlace-analysis/src` (chapter 01). Execution order is §0.6's
tree — when you need to know *when* a pass runs, read
`crates/unlace-decomp/src/infra/universalaction.rs (universal_sched)`
and search for the pass's constructor, never the folder.

Conventions worth knowing before reading anything:

- **Tests ride in sibling directories**: a module `foo.rs` ends with
  `#[cfg(test)] mod tests;` and its tests live at `foo/tests.rs` (e.g.
  `crates/unlace-decomp/src/infra/universalaction.rs` +
  `crates/unlace-decomp/src/infra/universalaction/tests.rs`).
- **C++ citations in code comments** (`decompiler/cpp/<file>.cc`) are upstream
  Ghidra anchors at the pinned `GHIDRA_REV` (`docs/history.md`) — the tree unlace
  was ported from — not paths in this repository.
- **`Funcdata` methods are phase-owned**: find the owning phase through the impl
  map (§0.3) rather than grepping one giant file.
- Option metadata lives in the generated catalog
  ([docs/options.md](../options.md)); the phase model at a glance in
  [docs/phases.md](../phases.md); intentional default divergences, their
  measurements, and the original derivation study in `docs/history.md`.

Suggested order for a first full read: this chapter, then 01 → 02 → 03 (the
world up to SSA), then 04/05/06 as one unit (they converge together, §0.6), then
07 → 08 → 09.

Formal byte-addressed stack objects may cross entry SP=0. The mapping helper
`crates/unlace-middle/src/p0_knowledge/wrappedstackmap.rs` represents
that object with one whole native JOIN mapping and two mapped precision-piece
entries, one ending at the stack space mask and one starting at zero. Their
logical offsets preserve the object's byte positions in either endianness.
The precision pieces do not increase the whole-mapping count. A stack-scope
snapshot records the main JOIN address and reconstructs its pieces on reload.
Ordinary address spaces and word-addressed stack spaces retain the existing
overflow rejection. Same-size retyping updates the shared type; changing a
joined symbol's size is rejected without changing its mappings.

Function serialization keeps the physical entries internal and gives each
wrapped symbol a distinct temporary storage address from the normal analysis
unique allocator. Ghidra cannot store two stack pieces as one variable, and
its emergency JOIN fallback otherwise collapses same-size awkward joins into
one unique location. The wire carrier preserves the symbol id and logical
size, avoids the emergency location, and is reused while its reserved size
matches the symbol. A size change after removing mappings reserves fresh
storage; an unrelated JOIN mapping on the same symbol retains its native
encoding. Each snapshot records the whole JOIN that owns its physical piece,
and rebuild carries that JOIN only once.
Reserving it creates no analysis varnode and changes no physical mapping or
emitted C. Ghidra receives temporary storage for the logical local, rather than
a persistable ordinary stack-variable location; ordinary symbol storage and
register-plus-stack parameter JOINs keep their existing encoding.

### Variable-use provenance lookup

When attaching rendered line and address evidence to reported variables,
`crates/unlace-decomp/src/infra/decompile_drive/varrefs.rs`
collects the requested parameter and stack-storage keys, then traverses the
varnode bank once. Only matching storage buckets are retained for this render;
there is no cache across IR edits. Parameter keys preserve exact address-space
identity and byte width, and input varnodes take precedence at parameter storage.
Stack keys preserve the existing address-space-index check and normalize offsets
to the stack space's signed address width. Reused storage still requires a unique
high variable or a unique matching name. The existing named-high and address-taken
parameter fallbacks remain in their original order, so the index changes lookup
cost rather than which rendered uses belong to a variable.

### Raw p-code query

`unlace raw-pcode` (`crates/unlace-cli/src/disassemble/raw_pcode.rs`) lifts
each instruction with `Translate::one_instruction` before the decompiler
pipeline and reports the opcode and ordered varnode tuples beside the exact
loaded bytes the translator consumed. It resolves its operand, its window and
its program load through `unlace disassemble`'s path, so a caller-bounded window
takes the same windowed load. The straight-line walk never guesses: it stops at
the first instruction that does not lift or that would cross the window or the
end of mapped memory, and returns the lifted prefix, its exclusive end, the
failure and exit status 1. A lift that includes a delay slot reports the
combined byte span and the slot's operations in the same row.

The `--follow` walk (`raw_pcode/flow.rs`) reads each lift's successors with the
rule `FlowInfo::xrefControlFlow` applies (`p2_lift/flow.rs`): a branch into the
constant space is p-code-relative and stays in the lift, ops after an
unconditional transfer that no relative branch skips are dead, and the lift
falls through unless its last live op is a BRANCH, BRANCHIND or RETURN or a
relative branch runs to its end. A predicated instruction therefore continues
the walk with a branch and a fall-through to the next address. Calls are
assumed to return. The walk visits direct successors inside its window, groups
the lifts into basic blocks, and reports indirect, out-of-window, overlapping,
over-budget and undecodable paths; its completeness flag is scoped to that
bounded walk and does not prove all dynamic execution paths.

When raw-pcode receives an odd ARM32 code pointer, its private decode context
starts in Thumb mode at the corresponding even byte address. The mode seed is
scoped to that query and leaves the loaded program's context unchanged.

## 0.10 Maturity levels

Hex-Rays gives its microcode a *maturity* (`MMAT_GENERATED` … `MMAT_LVARS`) that only
rises, so every pass knows what earlier passes have finished. The engine here is
Ghidra's single IR rewritten to a fixpoint (§0.6), and the Band-B passes have no
boundary between them, so maturity is not a property of the IR. It is a record of
**how far the scheduler has got through one pass of the `universal` restart
group** over this function. Facts become *settled* at fixed points of the tree, where
the actions that could still change them never run again in that pass.

The `universal` group may restart up to four times (`universalaction.rs (universal_sched)`, `max: 4`).
A restart re-runs the whole group, so a chain of calls needs one restart per call: each call's
prototype is known only after the previous call's return type is applied. Past the limit, the
function prints `Exceeded maximum restarts with more pending` (chapter 02).

**Levels**, in tree order. Each is reached when the node named in the second column
*completes*:

| Level | Reached after | What is settled from here on, for this pass |
|---|---|---|
| `raw` | nothing yet: the function was just built (flow is followed before the tree, §0.6), or cleared for a restart | — |
| `lifted` | `start` | the ops are lifted and the block graph is built; the tree follows no new flow (only a restart re-follows) |
| `calls-linked` | `funclink`, or `funclink_outonly` in the variants that keep only outputs (`noproto`, e.g. `jumptable`) | every CALL has its call spec, with its trials, and nothing adds a call spec later in the pass |
| `band-b` | `fullloop` (its fixed point) | heritage has reached every space and builds no more SSA; parameter and return recovery (`activeparam`, `returnrecovery`, `activereturn`) is final; type inference (`infertypes`) runs no more. The P3–P5 point of the embedder hooks |
| `cleaned-up` | the `cleanup` rule pool | the clean-up rewrites are done |
| `merged` | `copymarker` | HighVariables exist and are merged; the P6 point |
| `structured` | the final `blockstructure` | the structured block tree exists (later passes refine it); the P7 point |
| `prototype-fixed` | `inputprototype` | the function's own prototype (inputs, and the output from `outputprototype` before it) is fixed |
| `casts` | `setcasts` | casts are inserted |
| `complete` | `stop` | the pass is over |

Two facts are not levels, because the engine already tracks them exactly and
they are not tied to one node: **ssa**, "heritage has run at least once"
(the heritage pass counter is non-zero; before it, passes see the pre-SSA
window), and **high-variables**, "HighVariables are assigned" (set by
`assignhigh`). A query for either reads that state directly.

**Not monotone across restarts.** A level only rises within one pass. A restart
drops it back to `raw`: the in-tree restart calls `Funcdata::clear`, and the
outer re-flow of `run_pipeline` (§0.6) clears or rebuilds the `Funcdata`, and
the level is per-function state that does not survive a clear. A pass abandoned
for an early restart (`earlyrestart`), or cut by the per-function deadline, does
not reach the levels after the point where it stopped. A paused pass (the callee
contract's pause in `activeparam`) resumes at the same action and keeps its level.

**Reduced root variants.** A variant is a filter over the same tree (§0.6), so a
level is reached only when its node survives the filter. Levels can be skipped (`normalize` has no
`merge` group, so it never reaches `merged`), but the order never changes. The jump-table sub-query (§2.3) runs on its own partial `Funcdata`, so
its levels never touch the function being decompiled.

**Where it lives.** The levels, facts and queries are
`crates/unlace-middle/src/substrate/maturity.rs`; the level sits in a
per-function state slot that `Funcdata::clear` drops. The driver marks the nodes in
`crates/unlace-decomp/src/infra/universalaction.rs (settles)`, which sets
`ActionBase::settles` on the materialized action (a pool and a group keep it through
`clone_filtered`), and `ActionGroup::apply`
(`crates/unlace-middle/src/infra/action.rs`) advances the function when a marked member
completes, unless the pass was abandoned or is past its deadline. `run_pipeline` marks the
function as driven by the full root before each perform.

**Use.** A pass asks `fd.is_settled(fact)` for a fact, or `fd.maturity()` for the
level. The pre-SSA passes of mainloop's head (`cleanupcode`, `gojumpchain`,
`gomorestack`, `gowritebarrier`, `ptrauthtrap`, `chkstkdarwin`, `rustprobestack`,
`outline`, the lowered-switch install) ask `is_settled(Fact::Ssa)` instead of reading
the heritage pass counter, and `condstmts` asks `is_settled(Fact::HighVariables)`;
both are the same test by definition. So do `stackbytecopy` and `passthrough`'s Go
stack-guard claim (`Fact::Ssa`, the pre-SSA window) and `inputprototype`'s trial
typing (`Fact::HighVariables`). `gotoreduce` and `ifelseflatten` assert the
casts and the block structure they edit. In the one-shot tail, `startcleanup` and
`inputprototype` assert dataflow (fullloop's fixed point), `assignhigh` clean-up,
`mergerequired` and `markexplicit` high-variables, `outputprototype`, `namevars` and
`setcasts` merge, `mapglobals` prototype, and `prototypewarnings` casts. Around them, `armfloatargs` and
`returnselector` assert clean-up, `typevote` merge, `calltargettype` prototype, and
the structure tail after `setcasts` (`postinc`, `taildup`, `gotochain`, `crossjumprevert`,
`dedupitetail`, `iteregion`, `iteboolean`, `gotosink`, `crossjumptail`,
`guardedloop`, `paramcopyhoist`) casts. A pass that relies on an earlier phase states it with
`debug_assert_settled!(fd, Fact)`, which checks only in debug builds and only for
a function driven through the full `decompile` root (`run_pipeline`). A unit test
that applies one action to a hand-built `Funcdata`, or a reduced variant, is not
held to the tree's order. The level is reported by the console's `phase status` (`maturity: <level> (settled:
<facts>)`, after the three option lines, when a function is selected), and
`unlace decompile --trace` prints that dump on stderr after the C (`docs/cli.md`).
Marking a level changes no analysis: it is a record of where the scheduler is, not
a new decision.
