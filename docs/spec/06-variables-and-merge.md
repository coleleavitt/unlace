# 06 — Variables & merge

```yaml
Anchors:
  - crates/unlace-bandb-base/src/p6_variables
  - crates/unlace-bandb-core/src/p6_variables
  - crates/unlace-bandb/src/p6_variables
  - crates/unlace-middle/src/p6_variables
```

This phase turns SSA values into *human variables*: it decides which Varnodes
are the same source-level variable (`HighVariable` formation, §6.1), carves the
stack frame into named locals (§6.2), gives storage-less values a durable
identity (§6.3), and — because none of these decisions may be revisited by
simplification — runs its committing half strictly *after* the Band-B fixpoint
(§6.5). Per the schedule (00-overview §0.6) the phase is split in two: the
*preparatory* members run inside `mainloop` and co-evolve with SSA and types
(`ActionRestrictLocal`, `ActionDynamicMapping`, `ActionRestructureVarnode`,
and `stackstall`'s `ActionStackPtrFlow` plus the `stackvars` rules, followed
by `ActionRestrictLocalSavedLanes` after `stackstall`), while the
*committing* merge phalanx (`ActionAssignHigh` through `ActionCopyMarker`) is a
one-shot tail after `fullloop` exits — the exact order is the pass tree in
`crates/unlace-decomp/src/infra/universalaction.rs (universal_sched)`.

Option defaults and flip guidance for every option named below live in the
generated catalog ([docs/options.md](../options.md)); the rows are defined in
`crates/unlace-decomp/phases.toml` and the intentional
default-divergences are DIV-3/14 in `docs/history.md`.

> Scope note: several actions of this phase live outside the `p6_variables`
> folder for file-lineage reasons — `ActionRestructureVarnode`,
> `ActionMappedLocalSync`, `ActionDynamicMapping`, `ActionDynamicSymbols`, and
> the `ActionStackPtrFlow` wrapper are in
> `crates/unlace-emit/src/p9_emit/coreaction_render.rs`, and
> `ActionRestrictLocal` is in
> `crates/unlace-bandb/src/p4_calls/coreaction_protos.rs`. Conversely
> `crates/unlace-bandb-core/src/p6_variables/funcdata_facing.rs` (the
> "facing type" a merged HighVariable presents at each read/write) is consumed
> by the cast placement of chapter [09 — Emission](09-emission.md).

## 6.1 HighVariables & Cover

**The artifact.** A `crates/unlace-middle/src/substrate/variable.rs
(HighVariable)` is an ordered list of member Varnodes that will render as one
named variable. Its derived state — boolean properties, data-type, name
representative, cover — is *lazily* recomputed under dirty bits
(`variable.rs (high_flags)`): any merge or membership change marks
`flagsdirty|typedirty|coverdirty|…` and the next accessor re-derives from the
members. This object-grain invalidation is P6's own feedback mechanism — no
pass re-runs when a HighVariable changes, the next reader just pays the
recompute. The type of the whole is the most specialized member type
(`variable.rs (HighVariable::get_type_representative)`, type-locked members
win), and the naming storage is chosen by a fixed preference ladder
(`variable.rs (HighVariable::compare_name)`: name-locked > unaffected >
persistent > input > address-tied > … > earliest-defined). HighVariables live
in a per-function arena (`variable.rs (HighVariableBank)`), created for every
Varnode by `ActionAssignHigh` (`Funcdata::set_high_level`) at the head of the
phalanx. The arena hands out ids in increasing order and never reuses one
within the function, so it stores the HighVariables in a vector indexed by id
(`variable.rs (HighSlots)`): a lookup is one index, not a tree search, and
iteration still runs in id order. Each slot holds its HighVariable boxed, because
merging erases most ids and every Varnode created later takes a new one: an
erased id keeps an empty pointer until the function ends, not a whole
HighVariable. Merging looks both HighVariables of every
pair it tests up several times, which made the tree search most of
`ActionMergeType`'s time on a function with thousands of same-typed variables.
Overlapping storage pieces of one symbol are tied together by the
`variable.rs (VariableGroup)`/`(VariablePiece)` model so a 4-byte read of an
8-byte slot stays a *piece* of the same group rather than a rival variable.

Address-reference HighVariables contain a constant offset rather than the
object's storage. `varmap.rs (ScopeLocal::symbol_storage)` exposes the referenced
Symbol's whole mapped locations for P9 source comments. A declaration shared
by grouped or partial highs reports their combined homes; the diagnostic does
not change the group's type, name, or merge decision.

**Register parameters bind only at the function input.** A parameter Symbol is
created by `varmap.rs (ScopeLocal::add_param_symbol)`. When no Scope owns the
parameter's storage, its map entry is limited to the function's use point (the
entry address minus one), so only the input Varnodes take the parameter's name
and the Symbol is not address-tied. A register is owned by no Scope, and neither
is any join: a 64-bit integer or `double` in a 32-bit register pair, a PowerPC
`float` held in a 64-bit FPR, a small struct split across two registers, or a
struct split between registers and the stack (ARM, MIPS o32, RISC-V). The
per-piece entries `Scope::addMap` adds for a join inherit the same limit. The
join case matters. Without the limit, the whole-function piece entry links any
later write of one of the parameter's registers to a piece of the parameter. An
ARM call that reuses `r3` for the call target, or a big-endian PowerPC call that
loads the next argument into `r5`, then prints as `v._4_4_ = o->wide; ... (v,5)`.
That statement overwrites half of `v`, but the call still reads the original `v`.
A struct in `r2`, `r3` and the stack whose function loads the next call argument
into `r3` printed as `s.y = *k; ... take3(...,s.y)` the same way. The stack piece
of such a parameter is still read through its input, so `d.field_b` keeps the
parameter's name.

A standalone name or type assertion on a parameter must update both its scoped
Symbol and the prototype used on the next decompile. Chapter 00 describes the
replay of those edits by parameter slot and input storage. In particular, a
conditional write to the same register must still test the incoming parameter,
and the signature and body must agree on its edited name and type. The generic
Symbol replay collectors in `database.rs` exclude category-0 parameters, whose
prototype seed recreates their input-scoped entries. Seeding the same parameter
again as a locked local can separate it from its input HighVariable.

Parameter materialization queries storage at the function's entry usepoint.
A later usepoint-scoped register local at the same address is a separate Symbol
and retains its non-parameter category. Once the naming pass selects an entry
by storage and usepoint, it assigns or reads the name through that selected
Symbol; a second storage-only overlap query could bind the other register
lifetime. The printer likewise uses the linked Symbol's category (chapter 09).

The standalone assertion resolver identifies a printed local by its exact
storage width and native definition usepoint, while the parameter keeps
entry-minus-one. Independent locals may reuse a parameter's register at another
width or retain saved copies whose covers overlap. When one native definition
cannot distinguish the selected HighVariable, the resolver requires a unique
dynamic dataflow anchor instead of accepting an ambiguous storage mapping.

**Cover.** A variable can only absorb another if their live ranges do not
collide, and the live range is the
`crates/unlace-middle/src/substrate/cover.rs (Cover)`: per basic
block, one interval from a start point to a stop point in the block's op order
(sentinels for block-begin/block-end/function-input). Interval comparison
returns a three-level verdict — 0 no overlap, 1 boundary-touch only, 2 real
interval overlap (`cover.rs (CoverBlock::intersect)`); boundary touches are
*allowed* in a merge (one variable dying exactly where the other is defined is
the normal copy chain). A whole-cover test walks both block maps in order and
reports the strongest per-block verdict (`cover.rs (Cover::intersect)`,
`(Cover::intersect_list)` at level 2 for the candidate blocks).

... (+4515 lines) [see remaining: rtk proxy git -C /home/cole/RustProjects/active/unlace-wt-i1165d show origin/main:docs/spec/06-variables-and-merge.md | tail -n +131]

## 6.6 Directed merges: split and map

Two `--assert` directives override the merge decision for one named variable. Both key the instance, not the printed name, so they survive the rebuild that a second decompile makes.

- `split <addr> <storage>` (console `split local`) names the instance of `<storage>` defined or used at `<addr>`. The merge refuses to join that instance with another variable through the same isolated-variable test an isolated local uses (`isolated::split_holds`). Nothing else about the variable changes.
- `map <symbol> <symbol>` (console `map local`) names two printed locals. Each resolves to its key, the storage and defining instruction. The next decompile forces the first onto the second before the adjacent merge (`mapmerge::apply`). `Merge::merge` still refuses a pair whose live ranges intersect, so a `map` never fuses two variables that are live at once.

A `split` or `map` that matches no instance is reported as a console warning (`stablenames::directive_report`) after the decompile, since it changed nothing. A run shows whether each one fires on a real binary.

### (unlace) `registerpairs` -- two 4-byte registers as one 8-byte value

Option `registerpairs` (default **off**, issue #1170). The default merge refuses
two partial pieces of one value (`merge_test_required`, piece-size rule). With
the option on, the two halves of a `PIECE` whose output is 8 bytes may merge:
`MergeContext::register_pair_joinable` answers for such a pair, the rule is
skipped for that pair only, and `Merge::merge_register_pairs` (run after
`merge_adjacent` in `ActionMergeAdjacent`) merges it through the existing
piece-group merge. The size test is `registerpairs::is_pair_sizes`. Unit tests
cover the size test and the piece rule on a mock context.

Measure before flipping the option on by default.


## 6.x Address and arithmetic guard (phi and COPY)

A phi (`MULTIEQUAL`) merge refuses a pair where one HighVariable is used as a `LOAD` or `STORE` address and the other is defined by pure integer arithmetic, through `COPY` chains (`Merge::phi_address_arith_conflict`). That guard is unconditional. The COPY merge in `Merge::merge_opcode` applies the same test only when option `copyaddrarith` is on (default off, issue unlace-1224). Both checks are structural, so they hold when both types are `Unknown`.