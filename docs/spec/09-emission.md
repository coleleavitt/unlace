# 09 — Emission

```yaml
Anchors:
  - crates/unlace-emit/src/p9_emit
  - crates/unlace-ctree/src
```

The CLI's `functions --json` serializes borrowed inventory records through
`crates/unlace-cli/src/decompile_all/functions_serialize.rs`. It visits
one record at a time without constructing a document-wide `Json` array or
copying names and aliases. Records go directly to the stdout boundary's buffered
writer through a fixed 64 KiB serialization buffer, so no complete output string
is retained. `serde_json` owns the JSON structure and indentation; an adapter
preserves ASCII-safe string escapes, including DEL and UTF-16 surrogate pairs.
Both this adapter and the shared `jsonfmt` string writer use `UnicodeEscape`
from `crates/unlace-cli/src/jsonfmt/writer.rs` for Unicode escapes.
Field order, optional fields, numeric spelling and the trailing newline are preserved.
`scripts/bench_functions_macho.py` generates an arm64 Mach-O with a configurable
number of one-instruction functions for reproducing inventory memory measurements.

An integer SUBPIECE of an implied struct value preserves the extracted width
when rendered as a field access (`fieldextract.rs`). If the field is wider
than the result, the emitter converts the field to the operation's integer type
before surrounding expressions can widen it again. Thus narrowing a 64-bit
field to signed 32 bits and then returning 64 bits keeps both conversions.
The same extraction uses C casts, Go conversions, or Rust `as` expressions;
the diagnostic `nocastprinting` setting still suppresses those conversions.
An interior slice shifts the field first; its shift follows the input storage's
byte order, so offset zero within a big-endian field denotes its high bytes.
The field expression is evaluated once. Complete integer fields of the same
type retain their existing spelling. Enum, float, pointer, boolean, volatile,
incomplete and bitfield cases retain their existing paths, as do accesses
through an explicit symbol. This corrects field extraction; it does not supply
missing Rust signedness conversions in surrounding expressions.

Standalone C output qualifies whole function-address expressions through
`crates/unlace-emit/src/p9_emit/funcptrnames.rs`. A named
SPACEBASE reference must have code type and resolve to the exact function entry.
The recovered global symbol and live function database must agree on its leaf
name and complete namespace path at the instruction's use point. This preserves
explicit high-variable renames and declines conflicting aliases, data objects,
interior addresses and remote-provider contexts.
The shared `namespaces.rs (plain_scope)` spelling check also guards P1
DWARF alias reconciliation. Every namespace component must be a plain ASCII
C++ identifier rather than a keyword. Rust reference/pointer type names, template spellings, anonymous scopes
and other unspellable paths retain their previous expression: prefixing `fmt`
with a raw `*mut T::` or `char::` would not name a C++ function.
The existing `namespacestrategy` policy controls the prefix: `minimal` uses the
caller namespace and local-name collisions, `all` includes every named namespace
and any global root needed to disambiguate a local, and `none` emits the bare
name. Local scopes belong to the function's detached database; namespace lookup
uses only scope identities from the live architecture database. Scope tokens
precede the existing symbol atom, preserving its instruction and varnode tags.
Rust reuses the same exact-function proof and applies Rust module lookup through
`rustfuncptr.rs`. A foreign function address keeps the module path that
distinguishes its target: a startup wrapper named `main` passing
`r17_probe::main` must not pass its own `main` instead. A required global root
is spelled `crate::`: sibling and ancestor module targets start at the crate
root, while an unshadowed same-module or descendant target can use a relative
path under the minimal policy. The all-namespaces policy retains the full target
path and roots it when the caller belongs to a module. Ordinary namespace
components that are Rust keywords
use raw identifiers, such as `r#type::callback`. Explicit `crate`, `self`,
`Self`, `super` and `_` scope names are refused rather than being reinterpreted
as Rust path operators. Primitive type names, reference/pointer type paths,
templates and anonymous scopes are refused. This qualification applies only to
ordinary identifier function names; it does not reconstruct generic functions
or type-associated paths. Same-scope values that need
no qualifier keep their bare spelling, and `none` retains its explicit bare-name
policy. Direct calls, callback variables, data/interior addresses and C/Go
emission are unchanged. The prefix remains a sequence of scope tokens, so the
original function-value atom keeps its instruction and varnode tags.

Typed byte-copy stores explicitly convert a pointer initializer to its declared
pointer type when the rendered operand is not already a pointer that type accepts
implicitly. The operand may carry the pointer bits through an unsigned integer
cast, be a raw constant, or point to an unrelated type; a pointer compound literal
cannot accept those expressions implicitly. The conversion preserves the bits
before `__builtin_memcpy` copies the object. An operand of the same pointer type,
or a `void *` on either side, is printed without the extra conversion.

C declarators preserve explicit type qualification. Qualifiers on a base or a
named typedef precede its name; qualifiers on a pointer follow its own `*`.
The declarator walk keeps those layers through arrays and function pointers,
so `volatile uint4 *p` and `uint4 * volatile p` remain distinct. This applies to
parameters, return types, declarations, and casts with either internal or target
C scalar names. A named typedef is printed by its alias rather than expanding
its inherited qualifiers.
When an access needs a cast for its width, the cast retains the pointee's
qualification. Value conversions ignore qualifiers (`cast.rs (cast_standard)`),
so a store through `volatile float *p` prints `*p = x;` with no cast; only a
pointer conversion that drops a `volatile` pointee still needs one.

A volatile annotation that covers only part of its mapped symbol renders the
covered member. An element of an array of scalars prints as `name[index]`;
every other partial cover (a struct field, an element of a multidimensional
array, a field inside an array element) uses the partial-symbol walk, including
through typedefs. A four-byte read at offset 20 in `volatile int cursor[3][2]` prints
`cursor[2][1]`, and one at offset 4 in `volatile struct S s` (`int a; int b;`)
prints `s.b`, not the bare symbol name. Each annotation still represents one
access of the original width.

A scalar access covering an entire array or aggregate still descends to the
covered element or field; a one-element array does not decay to its address.
The scalar-array shortcut requires the operation width to equal the element
width. Other widths retain their byte range through the partial-symbol walk.
With `partialaccess` enabled, pointer views of volatile annotations retain a
volatile pointee, including sixteen-byte views, so changing the spelling does
not change the access width or permit the C compiler to merge the accesses.

AMD64 Go direct-return atomic additions use
`goatomicreturn.rs (plan)`. The original instruction record must retain
its LOCK, STORE, old-value LOAD and UNLOCK identities and user-op names. The
entire live function must be one basic block containing exactly this update
and one returned new sum, with no unmatched operation. Both sums add the same
locked, signed input parameter to loads of the same pointer and byte width.
The target pointer traces only through bounded pure address operations to a
locked pointer parameter, and its pointee and return type are signed int32 or
int64. Transparent same-width COPY/CAST operations preserve result bits.
A live old-value consumer, flag, separate memory access, call, branch, second
atomic operation or unproved operand refuses the recovery.

The renderer emits one `atomic.AddInt32` or `atomic.AddInt64` call as the
complete return body. It expands the proved pure address once and reads the
delta once; no removed local declaration remains necessary. A parameter emitted as
`atomic` or `unsafe` refuses this form, as do flow overrides and failed
analysis. This path is Go-only and retains the instruction's statement provenance. It changes neither
SSA nor C/Rust rendering. A branch/return pair consuming the new value remains
explicit until a separate once-only binding proof exists; substituting an
atomic call for a repeatedly expanded pure sum would duplicate the effect.

This phase renders the finished decompilation: it inserts the explicit
cast/field-access operations a C compiler would need to *see* the recovered
types (§9.1), then walks the structured block tree of chapter 08 and the SSA
expression graph to build a token stream (§9.2), naming every value on the way
out (§9.3), folding in string literals and analysis comments (§9.4), and
choosing between pointer-arithmetic and array notation (§9.5). Everything here
is presentation: after `ActionSetCasts` the IR is only mutated by inserting
print-support ops (CAST, `PTRSUB #0`), never by changing computation. In the
registry (`crates/unlace-decomp/phases.toml`) P9 carries the
sub-decisions `cast-policy`, `naming-policy`, `literal-format`,
`pointer-notation`, `condition-form`, `brace-form`, `warning-style`,
`type-definition-preamble`, `constant-address-global`, and `external-refinement` — plus, via the `presentcompare` group row, the P9 half of the P3-declared `comparison-canonicalization` decision
(the console/`kassert` assertion writer — an output *consumer* that writes P0
assertions for the next run, not an algorithm of this folder). One P9-registered
pass lives outside the folder: the (unlace, GH-558) comparison canonicalizer
`crates/unlace-bandb-base/src/p3_dataflow/compareform.rs
(ActionPresentCompareForm)`, group `presentcompare`, is described with its
folder in chapter [03](03-ssa-and-simplification.md). Option defaults, tiers,
and flip guidance for the unlace settable options named below live in the
generated catalog ([docs/options.md](../options.md)); the upstream console
knobs (`nocastprinting`, `integerformat`, `nullprinting`, `inplaceops`,
`maxlinewidth`, `indentincrement`) are surfaceTable rows in `phases.toml`, set
via the console `option` command, and are not part of the settable catalog.
The intentional default divergences are DIV-1/2/5/6/7 and the C-surface
normalization defaults (DIV-34 brace placement, DIV-35 NULL printing,
DIV-36 compound assignments, DIV-37 truthy conditions, DIV-38 single-statement
brace elision, DIV-39 inline warning slugs) in `docs/history.md`.

An address-only local is declared from its mapped object's type
(`addressdecl.rs`), rather than the pointer-width constant used to reference
it. Thus a four-byte scalar reached through a saved `int *` remains an `int`,
even on a 64-bit target. Real storage representatives still determine their
own declarations, including wider and overlapping accesses. When another
directly accessed Symbol lies wholly inside the address width from the object's
start, the frame map has likely split one wider object, so the declaration keeps
the address width rather than shrink to the piece. A buffer whose other part
is reached only through pointer arithmetic leaves no such neighbour, so its
first piece is declared at the piece's type, as a directly accessed piece
already is. This corrects the declaration without extending `castobject`'s
permission to retype escaped locals.

A local mapped or declared as a struct or union keeps that whole record type
when its storage representative is an array member. The array-declaration
fallback must not replace the record with its first member: later field accesses
still require the complete object, including fields after that array.

With `stackviews`, a physical stack declaration can contain the scalar being
cast rather than itself being that scalar. Bit-transfer classification descends
through an exact member at the symbol offset and access width; a declared
FloatStorage or DoubleStorage therefore contributes its float member's C type.
An implied arithmetic expression retains its own type. Numeric FLOAT_* operators
keep their ordinary conversions.

Pointer field notation also uses the type facing the particular `PTRSUB` read.
A pointer loaded from a selected member of shared frame storage remains a pointer
to that member's pointee, even when an object name introduces a union backing.
The whole backing type cannot replace that pointer type: doing so would turn a
native `head->next` dereference into an unresolved `PTRSUB(head,0)` expression.

An isolated pointer declaration may name the value copied into an integer member of a declared frame array or record. C emission checks the type that the destination actually prints, rather than treating the pointer type carried by the COPY as the member's declaration. When a pointer is copied to a same-width integer member, it emits an explicit cast to that member's integer type. This preserves the native address value and produces valid C without changing numeric conversions or other output languages (`pointerstorecast.rs`). The same holds for any integer variable or member that a pointer-valued statement assigns: a plain copy, and a pointer addition or member address (`frame[0] = (unsigned long)&value[1];`). A copied variable that is itself declared as a same-width integer takes no cast, since only its storage was typed as a pointer; a source declared as a record, union or array keeps the cast, because it prints as the pointer member it reads (`x = (long)w.p;`), and a null pointer constant copied into integer storage prints as `0` rather than a cast `NULL`.

`crates/unlace-emit/src/p9_emit/stackversions.rs` separates memory
SSA bookkeeping from writes under `stackviews`. Generated-backing definitions
without the native stack-store mark describe reconstructed memory versions, not
additional C assignments. They retain their IR and provenance but do not print.
ABI-input materializations and original stores remain visible. COPY, CAST,
MULTIEQUAL and piece temporaries used only by those versions also do not print;
a reverse liveness walk retains any temporary reaching a real computation or
return, including a cached word read before later writes. Closed bookkeeping
cycles do not make a snapshot live. Unused temporaries cannot determine the type
of a live register value with which they were previously coalesced. In particular,
initializing four bytes must not read and rewrite an uninitialized eight-byte word.

When a changed-byte assignment replays a safe LOAD through a floating pointer,
it reinterprets the loaded float or double as an equal-width unsigned word before
constructing the byte-copy source or extracting subranges. Initializing an integer
compound literal directly from that LOAD would numerically convert its value.
The storage reinterpretation evaluates the LOAD once and preserves its bit pattern.

`crates/unlace-emit/src/p9_emit/stackmarkers.rs` distinguishes a
non-creating INDIRECT version over physical frame bytes from a C assignment.
With `stackviews`, cast insertion, statement emission and body counting
skip that placeholder and unique-space merge copies consumed exclusively by
such placeholders. Copies that feed an ordinary read and actual frame stores
retain their assignments. The native owner still executes and the memory version
remains in the IR for reaching definitions and alias effects; the printer neither
restores the preceding value nor copies bytes out of a constant's fictitious
fields. Register effects and creation markers keep their existing handling.

A `SUBPIECE` that extracts a four-byte float from an eight-byte scalar, or a
two-byte binary16 float from an eight- or four-byte scalar (an AArch64 FP16
vector load read lane by lane), preserves the selected bits
(`floatslice.rs`). C shifts an unsigned representation, narrows it to the
lane width, and reinterprets it through an anonymous union (`unsigned int`/`float`,
or `unsigned short`/`_Float16`); Rust uses the corresponding unsigned shift and
`f32::from_bits` or `f16::from_bits`. Before, a half lane printed as the numeric
conversion `(_Float16)(v >> 0x10)`. A floating source
first contributes its bit representation, without a numeric conversion. The
byte offset is a significance offset in either byte order. Partial-structure
intermediates use the stripped scalar type that their declarations expose.
The printer checks
the scalar widths, rejects out-of-range offsets, and evaluates the source once.
An implied source whose type is still undefined, such as an untyped load read
only by the extraction, takes the same path; one that traces back to an untyped
call result keeps its existing rendering, by the rule `bitcast.rs` applies
to same-width casts, because the slice does not infer a callee's return
prototype. Explicit floating conversion opcodes retain their numeric
conversion, and structured member extraction retains priority.

(unlace) Under `option nanignore none`, a retained widening `FLOAT_FLOAT2FLOAT`
whose input may be a signaling NaN and whose result reaches a conversion back
to the source format materializes its C result in a volatile compound literal
(`crates/unlace-emit/src/p9_emit/printc/ (PrintC::op_float_quiet_ir)`,
`crates/unlace-bandb-base/src/p3_dataflow/floatquiet.rs (feeds_round_trip)`):
`(float)(*&(volatile double){ (double)x })`. A C compiler erases a plain
`(float)(double)x` pair even with strict rounding flags. The literal evaluates
its input once and forces the wider format to exist in storage. The read goes
through `*&` because GCC drops a bare volatile literal assigned to a variable
(`v = (volatile double){ (double)x };`), which is how a widening shared by
several readers prints. Widenings that
feed arithmetic, comparisons, calls or stores, and every narrowing, keep
ordinary casts, because the compiler must perform those conversions. Already
quiet inputs also keep ordinary casts, and the default `nanignore compare`
never produces the literal. This applies to C emission; other output languages
retain their cast syntax.

A `SUBPIECE` whose destination is typed as a byte array, such as a temporary that
carries one word of a double into a declared `unsigned char` member, cannot cast
to that array type, and the functional `SUBnm` form names no declared function
(`bytearrayslice.rs`). The printer instead narrows the source's bits to an
unsigned word of the destination width, shifting by the byte offset as a
significance offset. A `float` or `double` source contributes its representation
through the same union reinterpretation, and a pointer is first widened to an
unsigned word of its own width. Integer sources shift directly, since the selected
bits lie inside the source. Sources of any other type, and destinations wider than
four bytes, keep the existing rendering.

Finite 32-bit floating constants in C carry an `f` suffix when the target
uses 32-bit `float`. Unsuffixed literals have type `double`: printing `0.1`
for a float constant changes both comparisons at `0.1f` and arithmetic
precision. A value `double` holds exactly is suffixed too, since the literal's
type still decides the type of the arithmetic around it: `(int)(x + 11.0)`
adds in `double` and truncates `x = 0.99999994f` to 11, where the binary's
float add rounds to 12. Double constants retain their ordinary unsuffixed spelling. This
does not change the pseudo-C `NAN`, `INFINITY`, or unknown-format tokens,
or the literal spelling of other output languages.

A same-width `CAST` between an integer and a 32- or 64-bit float is a bit
reinterpretation, not a numeric conversion (`bitcast.rs`). For this
path, `ActionSetCasts` inserts a `CAST` wherever the merged types of a value
and its reader disagree, so a `COPY` between the two kinds is either fed by
such a `CAST` already or writes an undefined destination that takes the bits
as they are. Each side's kind is the type the printed C gives it: a named
variable's declared type (a parameter's prototype type), and the value's own
type for an unnamed intermediate. A member varnode's own type can be stale
after merging and is not consulted for a named variable; reading it would print
a float constant stored to a float global as its integer bits, and would send a
value copied between registers through two opposite unions. C emits an
anonymous union compound literal,
`((union { unsigned int from; float to; }){ .from = x }).to`, which evaluates
`x` once; a signed result names the signed word (`int`, `long long`) as the
member instead of adding a cast. Rust
emits `f32::from_bits`/`f64::from_bits`, converting the operand with `as
u32`/`as u64` unless its declared type already is that word, or `to_bits()`;
a literal operand is narrowed to the transfer's width first. A
floating constant read as an integer prints its stored bits, preserving NaN
payloads. An untyped call result does not establish an integer return contract
and keeps its existing conversion, unless the callee declares what it returns
(`bitcast.rs (states_a_return)`): a locked output, the return its own
decompile stated to `callrettype`, or a value other than a float its last
decompile returned (`voidret`'s record; raw bytes print as `unsigned int`), each
of which the listing prints as its prototype. A statement counts only in the
storage and width the caller reads the result from (through the temporary the
cast pass gives the call): a callee recovered returning `rax` says nothing of
the `xmm0` its caller reads. A float callee is not counted, because a cast to
a float of its untyped result converts nothing. In the other direction, a call
whose callee states a float, or was last recovered returning one, in the storage
and width of the call's output, a floating register of the call's model, and
whose result the caller holds as an integer
of that width, or as raw bytes it does not only keep in memory
(`callrettype.rs (float_held_as_bits)`, chapter 04), writes a float
temporary that a `CAST` reads
(`coreaction_casts.rs (Funcdata::cast_narrowed_call)`), so the move of its bits
prints as a reinterpretation: `return getd(a0,a1);` from an `unsigned long`
function, beside `double getd(..)`, now prints
`((union { double from; unsigned long long to; }){ .from = getd(a0,a1) }).to`.
crazyflie's `fabsf` clears the sign bit in a core register and hands the word
back in `s0`; its readers printed `(float)sub_80043b8(a0)` beside `unsigned int
sub_80043b8(unsigned int a0)`, a conversion of the bits, and now reinterpret
them. These operations stay visible under cosmetic
cast suppression. `FLOAT_INT2FLOAT`, `FLOAT_TRUNC` and `FLOAT_FLOAT2FLOAT` keep
their numeric conversion behavior. The representation uses the target's
ordinary 32-/64-bit integer and IEEE float storage widths. A same-width storage
`CAST` between a float and a native byte-addressed pointer also preserves bits.
C first reinterprets a float as the unsigned word before casting that word to
the requested pointer type; the reverse direction casts the pointer to the
unsigned word before reinterpreting it as a float. These pointer casts remain
visible with cosmetic cast suppression. Rust uses the corresponding unsigned
word casts with `from_bits` or `to_bits`. Other pointer widths and addressable
unit sizes do not enter this path.

The x87 integer conversions (`x87_float_to_int16/32/64`, chapter 02) produce
signed integer bits of their own width (`coreaction_infertypes.rs
(output_type_local)`), even when the memory they store to is later read as a
float. Without that type an unknown output adopted the float reader's type and
the store printed as an implicit numeric conversion: `*(float *)&storage[4] =
x87_float_to_int32(..)` wrote the float `1.0f` where `FISTP` writes the word
`1`. When such a result lands in a same-width float output, `cast_output`
routes it through an integer temporary (`coreaction_casts.rs
(Funcdata::cast_narrowed_call)`) so the move prints as the union
reinterpretation above. A byte-array global's merged high type can be an
unresolved aggregate while the store prints a scalar float view; for a
float-typed `CAST` output, `storage_transfer` then judges by the output's own
type instead of that aggregate, keeping the reinterpretation.

A `COPY` can join a float and an integer without any `CAST`: into or out of a
scalar member of a declared aggregate, where the merged varnode keeps the type
of the value it carries while the C prints the member's declared type; through
a varnode whose own type is an unresolved partial struct or union; or between
plain scalar variables whose C declarations differ, such as a float stored into
a variable declared as an equal-width word. A `COPY` moves bits, so whenever
the two sides print as a float and an integer (or native pointer) of the same
width it takes the same bit transfer (`bitcast.rs (storage_transfer)`).
A scalar global whose recovered type is unknown does not qualify, so a float
stored to it keeps its value spelling. Each side's kind is the type the C prints it with: a side whose bytes
no member names, printed by partial access as `*(T *)&storage[k]`, has that
`T` (`printc/ (PrintC::partial_piece_type)`), so a word moved between two
such pieces stays a plain copy rather than reading the unsigned word into a
float. A side printed through a named member path, with or without partial
access, has the scalar type of the member or truncating cast that path ends in
when it is the side's width, the same walk that prints it, so a float stored to
`store.real[2]` keeps its bits even when another incarnation merged into that
global supplies an unsigned word type. That printed type decides the side before
the unresolved-aggregate rules above and below, for a `CAST` as for a `COPY`.
The walk is operation-facing, so it resolves the union member the access
actually prints even when the variable's declared member agrees with the
varnode: an indexed word `items.integer[index]` copied into `items.real[16]`
reinterprets its bits. A named member of a stack-frame variable gives its
printed type only under `stackviews`; with that option off the frame side is
judged by its declared member type. A partial struct or union is never taken as a side's C type;
the value's own type stands in for it, except for a side that is a variable of
its own, not part of a struct or union symbol, whose declared type is that
partial aggregate: the declaration prints it as `undefinedN`, so the side is an
integer whatever union field its value resolves to, and a union word carried
through such a variable keeps its bits on the way in and out. A side that
prints as a whole scalar global (the global symbol covering it starts at its
address with its size and is not an aggregate or array) takes that global's declared
type ahead of the merged value's type, so a union `int` word copied into an
`int` global stays `g = k;`. A float an x87 `fstps` writes into a union record
therefore stores `((union { float from; int to; }){ .from = .. }).to` into
`record.first.tag`, a float `memcpy`'d into an `int` member stores its bits
rather than `r.tag = x;`, and a member holding a float's bits that is copied out
reads them back rather than converting the integer. A `COPY` whose two sides
print the same kind is unchanged.

The same `undefinedN` rule decides each side of a same-width storage `CAST`,
ahead of the scalar piece a frame-backed declaration would resolve to. When a
register holds both a union word and such a variable, the variable is still an
integer, so a float-typed `CAST` between it and an integer prints as a plain
integer conversion. Treating it as a float would convert the integer's value
rather than keep its bits.

A low-end integer `SUBPIECE` of a named 32- or 64-bit float similarly reads
storage bits before narrowing (`bitcast.rs (truncated_float_storage)`).
The selected storage view or declared scalar member type governs this decision,
even when a merged member's own type is integer: casting that float directly to a short performs a numeric conversion
and loses an integer result transported through FPU storage. C first reads the
same-width unsigned member of a union compound literal, then casts that word to
the truncated integer type; Rust applies `to_bits()` before the narrowing cast.
A float-facing input uses the same lowering instead of an opaque `SUB42`
intrinsic. Each input is evaluated once. Nonzero-offset extraction, integer
storage and numeric `FLOAT_TRUNC` operations keep their existing handling.
The canonical union members must match the target widths (`float`/`unsigned
int` at four bytes, or `double`/`unsigned long long` at eight); enums and
nonmatching data organizations keep their existing handling.
This is a storage-semantics repair without an inference option.

**Floating comparison negation.** `printc/ (PrintC::check_print_negation)`
uses the shared opcode complement table, which excludes ordered float
comparisons. Negating `FLOAT_LESS` or `FLOAT_LESSEQUAL`, whether through a
branch flip or `BOOL_NEGATE`, therefore prints `!(a < b)` or `!(a <= b)`.
The printer must not absorb the negation into `>=` or `>`: those ordered
comparisons are false on NaN, whereas the negated expressions are true.
Integer comparisons and floating equality/inequality still use their
complementary tokens. `tests/stages/minss-nan.toml` pins MINSS selection
with defaults and `nanignore none`; the CLI regression compiles the printed C
and checks its NaN payloads, signed zeros, finite values and infinities against
the authored instructions.
With `stackviews`, a variable whose C declaration is a 32- or 64-bit integer
word can carry a float's bits: a cached integer snapshot of generated
frame-union storage, or a variable the user retyped to a word. Every edge
between that word and floating arithmetic moves bits rather than converting
the value (`bitcast.rs (stack_float_input, word_result)`). A native
`FLOAT_*` op that consumes the variable, and a `RETURN` of it from a function
whose prototype returns a float of the same width, read it through the
single-evaluation union transfer for C or `from_bits` for Rust at that use only.
In C, a float result assigned to it, from a native floating op of that width
or from a call whose prototype returns a float or double, is stored through
the reverse union: `v1 = ((union { float from; unsigned int to; }){ .from =
adjust_value(first) }).to;`. The call is judged by its prototype's logical
result width, not the ABI register (an x87 `ST0` result is wider than the
`float` it holds). The store through the reverse union holds without
`stackviews` too, for any variable declared as an integer word: a plain
assignment would convert the value. A call whose prototype locks no output
counts when its callee's own decompile stated a float return
(`callrettype`) in the storage and width the call's result is read from: on a
soft-float ARM image `rd`'s `strd` of `clampd`'s `r0:r1` printed
`v1 = sub_10224(a0);`, turning 2.25 into 2, and now prints
`v1 = ((union { double from; unsigned long long to; }){ .from = sub_10224(a0) }).to;`.
Integer operations such as the sign-bit XOR keep the word
as integer, and values already declared as floats keep their ordinary
expression. Unnamed expressions and declarations that are not integer words
keep ordinary emission. `FLOAT_INT2FLOAT` remains a numeric conversion of its
input; `FLOAT_TRUNC` and `FLOAT_FLOAT2FLOAT` still perform their numeric
conversions after any required input reinterpretation.

**Condition form (P9/`condition-form`, `option truthycond`).** In boolean
contexts — an if/while/for/ternary condition, or an operand of `&&`/`||`/`!`
— a comparison against zero carries no information beyond the value's own
truthiness, so the unlace default (DIV-37) renders `if (x != 0)` as `if (x)`
and `if (p == NULL)` as `if (!p)`. The printer threads a
`CONDITION_CONTEXT` mod bit from the condition push sites
(`printc/ (PrintC::op_push_ir)` scopes it off across every
non-boolean-preserving operator, so a value use like `v = (x != 0)` never
rewrites), and `printc/ (PrintC::op_binary_ir)` consumes it — after the
negate-token flip has settled which comparison prints — by eliding the one
eligible zero operand (`printc/ (PrintC::truthy_other_operand)`: a plain
constant zero, directly or through one implied CAST, that is not
float-typed, enum-typed, or equate-named). The surviving operand keeps the
context bit, so stacked boolean comparisons collapse fully. `option
truthycond off` restores upstream Ghidra's explicit comparisons, exercised
by `tests/stages/cnorm-truthycond.toml`.

**Brace form (P9/`brace-form`, `option braceelide`).** A single-statement if
body renders braceless with the statement indented on the next line (unlace
default, DIV-38): `printc/ (PrintC::emit_block_if)` consults
`printc/ (PrintC::if_body_elides)` — the body must be a plain
single-statement `BlockCopy` leaf (exactly one op that the statement walk
would print, no label line, no comment positioned in the block), which also
rules out a nested `if` body so eliding can never capture a dangling else.
Multi-statement bodies, else arms, and loop/switch bodies always keep their
braces; the pre-existing `if (cond) goto L;` one-liner and the `else if`
collapse are unaffected. `option braceelide off` restores upstream Ghidra's
braced form, exercised by `tests/stages/cnorm-braceelide.toml`.

**(unlace) Decode-failure halt statements (`decodehalt.rs`, always on).**
A `CPUI_RETURN` the flow follower planted because the bytes would not decode
(chapter 02) is not a return, and printing it as one asserts something about the
program that the analysis never established. `printc/` renders the three
decode-failure halt causes as upstream `PrintC::opReturn`'s pseudo-calls —
`halt_baddata()`, `halt_unimplemented()`, `halt_missing()`
(`decodehalt.rs (halt_call_name)`) — and the P2 warnings land beside them
through the ordinary comment channel. `noreturn` halts keep the plain `return;`.
The elision below is suppressed for exactly those three causes: that statement
is the truncation marker, not the source falling off the end of a void body, and
eliding it deletes the only thing saying the body is incomplete — leaving its
warning attached to whatever decoded before it. A `noreturn` halt keeps whatever
the elision already did with it.

**Void tail-return elision (P9/`brace-form`, `option voidtailreturn`, default
ON, DIV-98).** The printer otherwise emits the function's final `CPUI_RETURN`
unconditionally, so a void function ends `... }` / `return;` / `}` — a statement
the C source it was compiled from does not have, because the source simply falls
off the end of the body. `option voidtailreturn off` restores that upstream
rendering, and the datatest and stage scripts that pin it set the option off.
`printc/ (PrintC::emit_function_body)` computes at most one elidable op per
function via `printc/ (elidable_void_tail_return)` and
`printc/ (PrintC::emit_basic_block_ops)` skips exactly that op. Four conditions
must all hold, and each has a named counterexample:

- the prototype returns void — a `return <value>;` is never redundant;
- the op is the tail of the LAST structured leaf, reached by descending only the
  containers that print no construct of their own (`Graph`, `Ls`), so a return
  nested inside an `if`/loop/switch arm is never touched;
- that leaf is not an unstructured goto target — bash `rl_echo_signal_char`
  prints `label_115e79:` directly above its trailing `return;`, and eliding the
  statement would leave a label with nothing after it, which is invalid C;
- exactly one structured leaf carries that RETURN op. `returndup` and `gotoreduce`
  clone a shared epilogue by ALIASING one op across several leaves, so
  suppressing by identity would also delete genuine mid-body early returns; a
  unique owner makes the elision positional rather than identity-based.

A `BlockCopy` mirror is resolved through to the bblocks block it stands for
(`printc/ (structured_leaf_tail)`) — the normal shape of a structured
function's trailing block, and the reason the direct `sblocks_basic_tail` lookup
is not sufficient. The motivation is measured and structural as well as
stylistic: pyjoern merges `FUNCTION_END` into its predecessor only when that
predecessor's sole successor is `FUNCTION_END`, so a source function whose tail
is an `if` or a loop has NO node there at all, while unlace's printed `return;`
re-materialises one — one extra node, one or two extra edges, and an
`is_exitpoint` role flip that on its own defeats the GED isomorphism test.

**Warning style (P9/`warning-style`, `option warnstyle`).** Analysis warnings
render as terse `// slug` end-of-line comments on the line they describe
(unlace default `inline`, DIV-39): `printc/ (PrintC::emit_comment_group)`
maps each WARNING-type comment through the slug table
(`printc/ (warning_slug)` — `no-return`, `branch-flip`, `return-dupe`,
`jump-as-call`, count-suffixed slugs like the header's `early-return x3` and
the `int3-pad x4` chapter 02 buffers for a decoded `int3`, where the count is
the pad's length in bytes; an
unrecognized text keeps its full body behind a `warn:` marker) and collects
it; `printc/ (PrintC::flush_eol_warnings)` appends the collected slugs as
one `// slug, slug` token at the owning line's last token — the statement
semicolon, the `if (cond)` header (braced, braceless, goto, and ternary
forms), the loop-header brace, and the function prototype for header
warnings. Non-warning comments (user comments, `dwarf_lines`) always keep
their banner-line form, and a body whose only pending comments are
inline-rendered warnings still qualifies for `braceelide`. `option
warnstyle banner` restores upstream Ghidra's full
`/* WARNING: ... */` lines, exercised by
`tests/stages/cnorm-warnstyle.toml`.

**Warning level (P9/`warning-style`, `option warnlevel`).** Which warnings
print at all is a separate choice from how they look, and it applies to both
styles. A warning is either a caveat, telling the reader something the C does
not show, or narration of a rewrite made for readability, after which the C
means the same as before. The default `all` writes every warning, as upstream
does. Under `caveats`,
`printc/ (PrintC::emit_comment_group, emit_comment_func_header)` asks
`warnlevel.rs (elided)` about each WARNING comment before collecting or printing
it, and leaves three kinds out.

- Narration, matched on the warning's kind (`functionwarnings.rs
  (Warning::kind)`): `branch-flip`, `tail-call`, `return-dupe`,
  `crossjump-dupe`, and the P8 header counts `early-return`, `switch-return`,
  `ite-dedupe`, `ternary` and `else-flattened`.
- A `no-return` on a call whose callee is no-return by name. The callee is
  the call spec recorded at the warning's address, and its name is matched
  against the `ElfFunctionsThatDoNotReturn` list `noreturn_known` reads
  (`noreturn_externmatch.rs (is_known_noreturn_name)`), so `exit`, `abort` and
  `__assert_fail` lose the comment while a discovered `sub_1cc60` keeps it.
- A `jump-as-call` whose call goes to one fixed target: a named callee, a
  direct `CALL`, a constant, an unwritten global (persist) slot, or a `LOAD`
  from a constant address. This is the `jmp *slot` of a PLT stub, which no jump
  table can hide behind; a jump through a computed target, which may be a
  switch whose cases went missing, keeps the comment.

A header warning is matched only as narration: a function-wide `no-return`
says the function itself never returns, which is not the call at its entry.
An elided comment is marked emitted and recorded nowhere, so the `--json`
`warnings` list and `warning_kinds` (which record what the render wrote) leave
it out. It also stops counting as a comment that forces braces under
`braceelide`. On a stripped `/usr/bin/ls` project export `caveats` takes the
warning comments from 709 to 37: 307 `branch-flip`, 127 `tail-call`, 69
`return-dupe`, 12 `early-return`, 9 `ternary` and 2 `crossjump-dupe` go,
as do 41 of 76 `no-return` (`abort`, `__assert_fail`, `exit`, `_exit`) and
105 of 106 `jump-as-call` (every PLT stub). The default stays `all` because
most of that is information, not repetition: only the 41 `no-return`
comments repeat what the call already says, while a `branch-flip` or
`tail-call` says where the C's shape differs from the machine code and a
`jump-as-call` says where a call is a jump. `caveats` suits an export an
agent or a reader scans for meaning, where those notes are noise; the
agent skill's export command sets it.

## 9.1 Casts

An equal-width `CAST` involving a complete struct or union transfers its object
representation in C (`aggregatecast.rs`). Emission uses a union compound
literal with the actual declared source and destination types, evaluating the
source once. Both types and both varnodes must have the same positive size;
field accesses use their field type. Numeric floating-point conversion opcodes,
incomplete records, arrays, and unequal widths are excluded, except sixteen
raw bytes (an array of `undefined1`, `aggregatecast.rs (raw_bits)`). That is
the factory's type for a 16-byte integer form such as `ZEXT816(0)`, whose value
is an `unsigned __int128`, so the union names that type for that side: a pair of
doubles returned in `xmm0:xmm1` prints as `((union { unsigned __int128 from;
unlace_complex_double to; }){ .from = ZEXT816(0) }).to`. Recursive layout
checks exclude padding, bitfields, and unions with shorter members; aggregate-typed
constant inputs are also excluded.
The operation's input-facing or definition-facing type must itself be an
aggregate; a scalar access backed by an aggregate stack declaration does not
establish a whole-object transfer. The destination is the type the printed
destination has: the declared variable or field type when the CAST's output is an
explicit variable, else the definition-facing type of the implied value. When an
explicit scalar variable receives a scalar source the transfer is not an aggregate
one and the scalar bit-transfer rules apply instead.

**The pass.** `ActionSetCasts` (registry row P9/`cast-policy`, group `casts`)
is scheduled near the very end of the pass tree — after `ActionNameVars` and
before `ActionFinalStructure`
(`crates/unlace-decomp/src/infra/universalaction.rs
(universal_sched)`); its driver is
`crates/unlace-emit/src/p9_emit/coreaction_casts.rs
(Funcdata::action_set_casts)`. It walks basic blocks in order and the ops of
each block in sequence (a snapshot per block, so ops it inserts are never
revisited), skipping unprinted ops and existing CASTs. Per op, in a fixed
order: repair PTRADD/PTRSUB ops whose pointer type no longer fits (below),
give every unresolved union edge a last chance to resolve, cast the *inputs*
first (the output token may depend on them), then the output.

**The decision oracle.** The per-edge question — "does this conversion need a
visible token?" — is delegated to the language's cast strategy,
`crates/unlace-emit/src/p9_emit/cast.rs (CastStrategy)`, with
`cast.rs (CastStrategyC)` the C rules (`CastStrategyJava` exists for the
deferred Java back-end, §9.6). The strategy answers four kinds of question:
does an assignment between two data-types need a cast (`cast_standard`); is a
ZEXT/SEXT/SUBPIECE representable as a cast at all
(`is_zext_cast`/`is_sext_cast`/`is_subpiece_cast`); does C integer promotion
already imply a conversion (`int_promotion_type` and friends); and what type
does integer arithmetic naturally produce (`arithmetic_output_standard`). The
simple case of `cast_standard`: identical types (or typedefs of the same base)
never cast; a value coming from `void` always casts; a size change always
casts; and within same-size integers the int/uint/bool/unknown family is
mutually cast-free unless the operator *cares* about signedness (the
`care_uint_int` flag comparisons and pointer targets set). Pointer pairs are
peeled in parallel first — different word sizes or different address spaces
force a cast, `void *` never does, and once inside a pointer the signedness
care is always on.

An unknown scalar destination prints as integer storage, so assignments from
pointers still require a conversion when `care_ptr_uint` is set. The unknown
metatype cannot suppress that conversion merely because its bit width matches
the pointer. Numeric values and compatible unknown pointees keep the existing
cast-free behavior. This also preserves the pointer bits stored through an
inferred integer pointer without changing the inferred destination contract.
An unknown call-argument type is instead an ABI placeholder unless that
parameter is type-locked. `unknowncasts.rs` checks the declared contract
before requesting the pointer conversion; untyped calls and internal user-op
arguments retain their pointer expressions and string literals.
With stackviews enabled, a volatile write uses its locked storage contract when
inserting casts. Its stored value is an assignment to declared C storage rather
than an untyped user-op argument, including a pointer view retyped by an object
assertion.

`FLOAT_TRUNC` converts a floating value to a signed integer of its output
width. If a merged variable is unsigned (including an unsigned enum), cast
insertion keeps a signed conversion temporary before converting its integer
bits to that variable's type. Boolean destinations retain their existing
conversion of the truncated signed value to a truth value. An unsigned
destination must not turn the floating conversion itself into a C
floating-to-unsigned cast: negative values in the signed range would
then acquire undefined behavior. Ordinary signed destinations retain their
existing conversion. This correctness repair is architecture independent and
needs no option; it does not model floating exception state or define C casts
outside the signed integer's representable range.

**Integer promotion.** C silently promotes small integers, so many extensions
must *not* print. The strategy classifies a sub-`int` value's promotion as
unsigned, signed, either, or unknown (`cast.rs
(CastStrategyC::int_promotion_type)`, an IR walk that recurses through the
value's defining ops; the promotion width is the target's `sizeof(int)`,
`cast.rs (CastStrategyC::new)`). A ZEXT/SEXT whose input promotes compatibly
is *implied* and emits nothing (`is_extension_cast_implied`, consumed by the
printer's extension arms in §9.2); comparisons and the signedness-sensitive
div/rem/shift ops only accept a cast-free operand when both sides promote the
same way (`check_int_promotion_for_compare`/`check_int_promotion_for_extension`).
When a constant's printed form would change its arithmetic class, the strategy
instead flags the constant for suffixing — `mark_explicit_unsigned` (the `U`
suffix) and `mark_explicit_long_size` (the `L`/`LL` suffix) — which the
literal formatter reads back at §9.2's constant push.

**Casting an input.** `coreaction_casts.rs (Funcdata::cast_input)` asks the
per-opcode `getInputCast` surface (`coreaction_casts.rs (get_input_cast)`)
what type the operator requires at that slot: LOAD/STORE coerce the pointer to
match the moved value, EQUAL-class compares coerce both sides to the more
ordered of the two operand types (an integer `==`/`!=` with a float operand
excepted, below), LESS-class compares and div/rem/shift gate on promotion, PIECE/SUBPIECE/INSERT never cast, and everything else falls to
the default `cast_standard(input-type-local, read-facing-high-type)`. A `None`
answer means no cast — only the constant-suffix marking runs; the STORE's value
slot returns `None` for a `code` pointee (`codescalar.rs`, chapter 05), which
is the printing half of that rule. Otherwise the
machinery avoids stacking tokens: a value already produced by a CAST is
retyped or bypassed rather than double-cast; a constant is simply retyped;
and a pointer-to-struct being read as pointer-to-its-first-field inserts a
`PTRSUB(ptr, #0)` — rendered as `&ptr->field` / `ptr->field` — instead of a
cast (`coreaction_casts.rs (test_struct_offset0)`). Only when all of that
fails is a real `CPUI_CAST` op inserted before the reader, with an implied
unique output carrying the required type. The new CAST inherits the union
field the reader had selected at that slot, both for a high whose own type
needs resolution and for the high's declared storage symbol when that symbol
is a union but the high's preferred type is scalar. The operand then prints as
`storage.integer` rather than a cast of the whole `storage` union, which C
rejects. Only an existing selection is copied; no field is chosen anew.

**A float stored into unknown bytes (unlace).** `cast_standard` needs no cast
into `TYPE_UNKNOWN`, so upstream prints a float stored through a pointer to
unknown bytes as `*puVar1 = fVar2`, a bit copy into an `undefined4`. unlace's C
declares unknown bytes as an integer, and the same assignment is C's numeric
float-to-integer conversion: a pointer whose other stores are integer bit
patterns (clang stores a `1.0f` constant as `0x3f800000` from an integer
register) printed its `vstr`, `movss` or `str s0` store as `v1[2] = a0 * a1 +
0.5f;` beside `unsigned int *v1`. At the STORE's pointer slot, when the
pointee (through typedefs and qualifiers) is unknown bytes and the stored value
is a float of the same size, `get_input_cast_store` asks for a pointer to the
value's type with the pointee's qualifiers (`floatstore.rs (pointer)`),
and the store prints as `*(float *)&v1[2] = a0 * a1 + 0.5f;`; the value slot
then matches its pointee and takes no cast. It applies only while unknown bytes
print as an integer (`realtypes` on, or an output language with no
unknown-bytes type, such as Rust's `*mut u32`): with `realtypes` off in C the
pointee prints as `xunknown4`, upstream's bit copy, and the store keeps
upstream's text. A float narrower than C's `float` (a half float) has no C type
to point at and is left alone. This is a correctness fix with no option.

**An address a RIP-relative instruction reaches (unlace).** In a
position-independent x86-64 image (`ArchContext::image_pic_x86_64`) the code has
no other way to hold its own data's addresses than `lea X(%rip)`: a
pointer-width integer constant in program data that some instruction of the
function reaches RIP-relative, and that the reading instruction does not spell
outright, is that address whatever reads it — a compare, a sum, a return — and
prints `(T)&dat_<addr>` at the constant's own integer type
(`globalref.rs (rip_targets, rip_word)`). `rip_targets` reads each basic
block's original instruction bytes, which keep the `lea` a folded constant came
out of, and takes every 4-byte window as a displacement from an instruction end
0, 1, 2 or 4 bytes past it (an immediate may follow the displacement). gcc torture
20021015-1's `*nextPtr != g_list` printed `*a4 != 0x4010`, which compiles to a
compare with the number. An address whose value, followed through joins,
copies and constant steps, is compared with a constant no instruction reaches
RIP-relative stays a number with it (`globalref.rs (compared_with_number)`):
gcc folds a loop's end into `lea 0x208(%rax),%rcx` after `lea bad_addr(%rip),%rax`,
and naming the start alone made builtin-prefetch-6's `v1 = (long)&dat_4060; do
v1 += 8; while (v1 != 17000);` loop forever. Of the 221 gcc torture and LLVM
SingleSource functions this changes, 118 go from failing to passing their
tests and none from passing to failing.

A function can also reach its own variable through the GOT: `cmp 0x2e42(%rip),%rdi`
loads the word of a relocated read-only slot, and the load folds to the address the slot
holds, which no instruction of the function reaches RIP-relative (gcc torture 931017-1's
`if (a0 != 0x4014) abort();` for `if (a != &x)`). `globalref.rs (relocated_targets)` reads
every slot of the `dynreloc_const` ranges (at most 4096 per range) and adds the values
that lie in program data to the addresses the image reaches, so the constant prints
`(long)&dat_4014`. The set is read when the function has an integer constant in program
data to decide, not for every function.

**An array-typed global read as a value (unlace).** A whole read of unnamed data
whose varnode is typed as an array prints `*(T *)dat_<addr>`, `T` the unsigned
integer of the read's width (`unsigned __int128` for 16 bytes): an array name in C
is its address (`printc/symbols.rs (array_value_pointer)`). clang's
`xorps dat_5030(%rip),%xmm0` in linpack's `dmxpy` printed `v ^= dat_5030` against
`extern char dat_5030[16];`.

**No cast to an array type (unlace).** C has no conversion to an array type,
so a cast whose type is an array is not printed in C
(`printc/casts.rs (push_cast_open)`): the value keeps the type it has. clang
-O0 initializes gcc torture pr42142's `int end[2] = { 10, 10 }` with one 8-byte
load from `.rodata`, which printed `*(unsigned long *)&v1 = (int[2])dat_2004;`;
strlen-5's table copies printed `(char[8])`.

**A NaN with a payload (unlace).** C's `NAN` is the quiet NaN, so a float
constant whose bits are another NaN (a payload, or an erased-flash
`0xffffffff`) prints as a reinterpretation of those bits,
`((union { unsigned int from; float to; }){ .from = 0x7fc00001 }).to`
(`printc/constants.rs (push_float_ir)`); `NAN` changed them.
**A pointer step at the element's size (unlace).** In C a `PTRADD` prints
`&base[index]`, which steps by the size of what `base` points to; when that is
`void` or a scalar of another size (a `va_list`'s `void *` `overflow_arg_area`
stepped by a 4-byte element), the base prints through a pointer to the element
first: the op's own pointer type when its pointee has the element's size, else
the unsigned integer of that size (`printc/vnpush.rs (ptradd_element_pointer)`).
`&((void *)ap[0].overflow_arg_area)[2]` stepped 2 bytes in GNU C, not 8. And C
dereferences no `void *`: a `void *` member a load reads through prints at a
pointer to what it loads (`printc/partial.rs (typed_pointer_read)`).

**A negative literal past `INT_MAX` (unlace).** C types an unsuffixed hex,
octal or binary literal above `INT_MAX` that fits 32 bits as `unsigned int`, and
negating it keeps it unsigned: gcc torture's divconst-2 `quot * (-0x7fffffffL -
1L)` printed `a2 * -0x80000000`, which C reads as `a2` times +2^31 once the
literal is converted to `long`, and the recompiled test aborted. A negative
constant whose magnitude lies in `0x80000000..=0xffffffff` prints in decimal in
C (`printc/constants.rs (integer_token)`): `-2147483648` is a signed `long` (or
`long long`), and converts to `int` with the same value where it meets one.

**A signed read of an unsigned-printing expression (unlace).** The `U` suffix
`mark_explicit_unsigned` gives a constant makes its whole C expression
unsigned (`a0 - 1U`), and so does an operand declared `unsigned` or
`undefinedN` at the expression's own width or wider, but the Varnode the
expression computes keeps the signed type the rest of the function gave it.
A reader that treats its input as signed -- `INT_SEXT`, `INT_SRIGHT`'s value,
`INT_SLESS`/`INT_SLESSEQUAL`, `INT_SDIV`/`INT_SREM`, `FLOAT_INT2FLOAT` -- checks
that signed type, finds nothing to cast, and the printed C applied unsigned
semantics where the machine applies signed ones: glibc's `__sigismember`
indexed its set by `(unsigned long)(long)(a1 - 1U) >> 6`, a zero extension
of `sig - 1`, and `v34 - 0x18U >> 6` shifted logically where the binary shifts
arithmetically. When the input of such a reader is an implied expression of
an operation that takes the sign of its operands, and one operand prints
unsigned at least as wide as the expression (a `U` literal is an
`unsigned int` unless its value needs eight bytes, so `0x80U - (long)s` stays
a signed `long`), `get_input_cast` asks for the signed integer of the input's
size (`crates/unlace-emit/src/p9_emit/signedread.rs (cast)`),
and the read prints `(unsigned long)(int)(a1 - 1U) >> 6`. The suffix stays: an
unsigned reader of the same expression (`4 < a4 + 2U`) still needs it. This is
a correctness fix with no option.

**An unsigned read of an expression C evaluates as signed (unlace).** The
mirror case: C promotes an operand narrower than `int` to `int`, so
`(*a1 ^ 0x80) - 0x80` over an `unsigned short *a1` is an `int` in C, and so
is `(int)a0 + 1`, while `arithmeticOutputStandard` types the 32-bit Varnode
they compute `unsigned int` (it takes the most ordered operand type and
knows no promotion). A reader that treats its input as unsigned --
`INT_ZEXT`, `INT_RIGHT`'s value, `INT_LESS`/`INT_LESSEQUAL`,
`INT_DIV`/`INT_REM` -- found nothing to cast, and the C read the value as
signed: `(unsigned long)((*a1 ^ 0x80) - 0x80)` sign-extended where the
32-bit operation zero-extends, and `>> 3` shifted in copies of the sign bit.
When such a reader's input is an implied expression at least as wide as
`int`, typed unsigned, whose C type is a signed `int` or `long`, the read
makes it unsigned (`crates/unlace-emit/src/p9_emit/unsignedread.rs
(cast)`): a plain non-negative constant operand of the expression's top
operation gets the `U` suffix when that operation's result bits do not depend
on its sign (`+`, `-`, `*`, `&`, `|`, `^`, negation; never a division,
remainder or shift, whose meaning the suffix would change),
or `UL` at eight bytes, so `(int)a0 + 1` prints `(int)a0 + 1U`; otherwise
`get_input_cast` asks for the unsigned integer of the input's size, and the
read prints `(unsigned long)(unsigned int)((*a1 ^ 0x80) - 0x80)`. The C
type is worked out bottom-up from what the text states: a literal from its
suffix and magnitude, a variable, a cast or a load from its type, an
extension the cast strategy hides from its input, and arithmetic by C's usual
conversions over promoted operands; anything else leaves the read alone. Neither
happens when the input's nonzero-bit mask clears the top bit (the
value is never negative, so both readings agree), or when the other operand
of a compare, divide or remainder is unsigned at least as wide (C then
converts this one itself). Expressions narrower than `int` are left to the
upstream integer-promotion checks (`checkIntPromotionForCompare`,
`checkIntPromotionForExtension`). This is a correctness fix with no option.

**A switch on an expression narrower than `int` (unlace).** A `BRANCHIND`
selector of one or two bytes is computed at its own width, so a byte
`a0 + 1` is 0x80 when `a0` is 0x7f, but C adds the promoted operands as
`int`: `switch(a0 + '\x01')` switched on 128 and missed the `case -0x80:`
the binary takes. The upstream promotion checks cast such an expression where
an extension or a comparison reads it, and nothing reads it at a switch. The
printer now casts an implied selector narrower than `int` to its own type,
`switch((char)(a0 + '\x01'))`, unless `intPromotionType` says its promoted
value already extends the way that type does
(`crates/unlace-emit/src/p9_emit/narrowselector.rs (cast)`). The
case labels already follow the selector's type. Only output languages with C's
integer promotion get the cast. This is a correctness fix with no option.

**A narrow equality of mixed sign (unlace).** An `INT_EQUAL` or `INT_NOTEQUAL`
of operands narrower than `int` compares their bytes, but C promotes each side
to `int` by the sign of its own type before it compares. The upstream rule casts
both sides to the more ordered of the two types only where an operand's
promotion is unknown (an implied sum, a product); an operand that prints as its
own type (a load, a call, a declared variable, a constant) keeps it. So a byte
sum cast to `unsigned char` met a constant that kept the `char` type of the
loaded byte, and `(unsigned char)(a1 + *a0) == '\x80'` was never true, since C
compares 0..255 with -128; a `char` load beside an `unsigned char` variable
differed the same way whenever the top bit was set. `coreaction_casts.rs
(get_input_cast_equal)` now also casts an operand whose integer type has the
other sign than the compared type, unless the nonzero-bit mask of either side
says its top bit is clear (a constant like `0x7f`, a value masked to seven
bits): such a side promotes the same either way, and the comparison then holds
exactly when the bytes do (`promotes_with_other_sign`). The constant
above is retyped and prints `0x80`, and a variable prints `(unsigned char)v`.
The more ordered type can also be `bool`, and casting an integer to `bool`
turns every nonzero value into 1: `(bool)*a0 == (a1 != 0)` held for a byte of 2
where the binary's byte compare does not. An integer operand beside a `bool`
of its size is the compared type instead (`integer_beside_bool`), and the
comparison prints `*a0 == (a1 != 0)`. This is a correctness fix with no option.

**Integer equality on float bits (unlace).** An `INT_EQUAL` or `INT_NOTEQUAL`
compares bits, but when the more ordered operand type is a 4- or 8-byte float
the upstream rule coerces both sides to the float, and the comparison printed
as a C float `==`: `(v.u == 0x80000000u)` printed `a0 == -0.0`, true for
`+0.0` too; `(v.u & 0x7fffffff) == 0x7fc00000` printed `ABS(a0) == NAN`, never
true; and an `==` of two floats' bits printed `a0 == a1`, false for equal NaNs.
The ordered integer compares already require an integer type and reinterpret
the float. `coreaction_casts.rs (get_input_cast_equal)` now requires the
integer operand's type, or `unsigned int` / `unsigned long long` of the width
(`float_bits_type`), so each float side takes a `CAST` that prints as the union
reinterpretation above and a constant is retyped to the integer and prints in
hex (`((union { float from; unsigned int to; }){ .from = a0 }).to !=
0x80000000`; Rust `(a0).to_bits() != 0x80000000`). The float comparison is kept
where, under the default (non-flushing) floating-point environment, it decides
exactly what the bit test does (`float_compare_is_exact`; with DAZ/FTZ set a
denormal's `ABS` compares equal to `0.0`): against a constant that is a normal number or an
infinity whose shortest digits, read back as a `double`, are its value
(`floatbits.rs (compares_as_a_float)`, chapter 05), so the bits of `1.0f`
still print `a0 == 1.0f`; and against `+0.0` when the other side is a
`FLOAT_ABS`, which is never `-0.0` and as a NaN equals neither, so
`ABS(a0) == 0.0f` stays. A constant whose shortest digits spell another double
(`-7.4544637e-06`, `1.4013e-45`) prints its bits instead.
`FLOAT_EQUAL`/`FLOAT_NOTEQUAL` are other opcodes and still print `a == b`.

**Narrowed call arguments (unlace).** Dead-code analysis counts only the
possibly-nonzero bits of a call input as consumed, so when a caller
zero-extends a sub-`int` value into its argument register the subvariable-flow
rules (chapter [03](03-ssa-and-simplification.md)) trim the input to the narrow
value: `RDI = ZEXT(x:2)` becomes the 2-byte `x`. The p-code is right, but C
promotes a sub-`int` argument expression to `int` before the call, so the
default arm alone printed `sink(a0 * 3)` for a callee that reads the whole
register, passing a value the binary never passed.

That trim is the evidence that the binary zero-extended. When
`crates/unlace-bandb-core/src/p3_dataflow/subflow.rs
(SubvariableFlow::try_call_pull)` narrows a call input whose non-zero mask lies
inside the logical mask (`crates/unlace-emit/src/p9_emit/truncarg.rs
(drops_only_zero_bits)`), `do_replacement` records the slot, its new size and
the call's input count on the call's `FuncCallSpecs`
(`truncarg.rs (note_trimmed_arg)`). A later trim of the same slot that
drops possibly-nonzero bits clears the record. A narrow input with no record
keeps its promoted form, because nothing says which extension the binary
used. Three kinds of input have no record: a narrow parameter forwarded
untouched, a sign-extension trimmed because the callee reads only its low
bytes, and an input that was narrow from the start. clang forwards a narrow
parameter as the register it received (`mov %dil,acc8; jmp sinki`), relying on
the caller's extension, so an unsigned cast there would pass 255 where the
binary passed -1.

The default arm consults `truncarg.rs (narrowed_arg_cast)` whenever
`cast_standard` asks for nothing. The input must be recorded, still at the
recorded size in a call with the recorded input count, narrower than
`sizeof(int)`, integer- or unknown-typed and not an enum, and in a slot no
declared prototype type-locks. For such an input it asks whether the
argument's promoted C value is already the zero-extension of the p-code value:
`int_promotion_type` answers for an expression, the natural extension of the
type the value prints as for a variable, a load or a cast, and a ZEXT always
is. The type it prints as is not always the one the cast strategy sees. A
one-byte value no pass ever typed is TYPE_UNKNOWN, which upstream's promotion
tables treat as unsigned, but `realtypes` spells it `char` in C output, and C
sign-extends a `char` wherever it is signed. A trimmed byte load (`movzbl`)
reads exactly that way, `sink(*(char *)(a0 + 3))`. The check therefore runs
through a view of the cast context (`coreaction_casts.rs
(FuncdataCastContext::with_unknown_byte_as)`) that reports a non-constant
one-byte TYPE_UNKNOWN as the signed `int1`, for the argument and for the
operands its promotion looks at. The view is on only when the per-function
`ArchContext::unknown_byte_is_char` says the printer spells such a byte
`char` (`realtypes` on, C output); with `realtypes` off the byte prints as
`xunknown1` and keeps the unsigned reading. When the promoted value is not the
zero-extension, the argument is cast to the unsigned integer of its own width,
as in `sink((uint2)(a0 * 3))` and `sink((uint1)*(char *)(a0 + 3))`. The cast
restores the zero-extension the trim removed. Two cases get no cast. The first
is an expression whose C value provably lies in `[0, 2^(8*size))`, such as
`(a0 != 2) + 6`, where promotion cannot change the value
(`truncarg.rs (c_range)`). The bound is taken over constants with a clear
sign bit, truth values, and `+ * & | ^` of those. The second is a slot whose
parameter type a declared prototype locks, because C converts the argument to
that narrow type itself. An argument that already prints as a truncating cast
(a SUBPIECE rendered `(char)v2`, every read of which is a call argument) is
retyped to the unsigned type rather than given a second cast
(`truncarg.rs (retype_truncation)`). Upstream Ghidra prints the promoted
form. Where the callee's own definition also declares the narrow parameter the
cast is redundant, though never wrong. Only an output language whose
`LangCaps::integer_promotion` is set gets the cast (C, read through
`ArchContext::int_promotion`). Rust arithmetic keeps its operands' width, so
`sink(a0 * 3)` with a `u16` `a0` already carries the truncation there. The rule
has no option because it only restores a conversion the binary performed.
Pinned by `tests/stages/truncarg.toml`.

**An `int`-wide trimmed argument.** The same trim cuts an 8-byte register the
binary zero-extended a 32-bit value into (`mov %edi,%edi`, any 32-bit write on
x86-64, `uxtw` or a `w` register on AArch64) back to the 4-byte value. C then
converts that `int`-wide argument to the callee's parameter by its own sign: a
signed `int` whose top bit is set reaches a `long` parameter sign-extended, the
opposite of what the binary passed, though promotion itself changes nothing at
this width. `narrowed_arg_cast` therefore also takes a recorded input exactly
`sizeof(int)` wide (`truncarg.rs (int_arg_cast)`), but only where the
callee is known to read the register wider: `decompile-all`'s callee-first
`protoorder` statement for the callee gives the parameter in the same storage
more bytes than the argument (`truncarg.rs (callee_reads_wider)`). Without
that statement the parameter may be exactly the argument's width, and C
converts to it exactly. Under it, an argument whose C type is signed
(`unsignedread.rs (c_int)`, else its read-facing type) and whose
nonzero-bit mask leaves the top bit possibly set is cast to the unsigned
integer of its width: `sinkl((unsigned int)v1)`. A declared prototype that
locks the slot again gets no cast. The signedness walk counts the same reader
as an unsigned demand (`truncarg.rs (zext_trimmed_arg)`), so a variable
it would otherwise re-declare `int` for a signed comparison stays `unsigned
int` there, and `sul(v2)` keeps zero-extending. A value the binary
sign-extended (`movsxd`, `sxtw`) leaves no record and keeps `sinkl((long)v)`.
Pinned by `tests/cli/zero-extended-int-argument-keeps-its-extension.json`.

The default arm has one more fallback, for the target of an indirect call. A
pointer to the prototype-less `code`, or to `void`, needs no cast under
`cast_standard`, which never casts to or from either, but C cannot call it.
When `calltargettype` recorded the type the call states for a target it could
not give that type -- its uses disagree, or a declaration fixes another type --
and the target is still such a pointer,
`crates/unlace-bandb/src/p5_types/calltargettype.rs
(uncallable_target_cast)` returns that type and the target is cast to it at the
call (chapter [05](05-types.md)), in C output only. With the same option on in
C output, `cast_standard` also prints no cast between a record's declaration and
its completed definition, which the factory holds as two types and C spells
alike (`CastStrategyC::with_record_identity`).

One value-changing case is still open. A 32-bit argument trimmed out of a
64-bit register keeps its `int` type, so `sink64(a0 * 3)` with `int a0`
reaches a callee defined as `void sink64(unsigned long a0)` sign-extended,
where the binary's 32-bit write zero-extended it. It is left alone because
nearly every `int` argument on x86-64 is such a trim, and the cast would land
on all of them to fix the few whose callee reads the full register.

**Byte-pointer arguments
(`crates/unlace-emit/src/p9_emit/pointerargs.rs`).** Buffered
`decompile-all`, `decompile-project` and `decompile-graph` reconcile C calls after selecting their
final successful function results. When a caller passes the address of a whole
scalar local or parameter to a character-pointer parameter (`char *`,
`unsigned char *`, or an undefined byte printed as `char`), the call is cast to
that emitted parameter's type: `sink((unsigned char *)&v1)` for `unsigned long
v1`. Parameter position and finalized ABI storage must agree. The local keeps
its declared type and width; C allows a character pointer to access its bytes.

The printer records declarations and exact argument positions with each result,
only for a driver that asks; the batch that returns the final results applies them.
The buffered driver uses only the accepted results, after any type convergence
or worker structure renaming. Failed, omitted, and conflicting definitions
cannot supply a cast. Workers transport the records; this reconciliation never
re-decompiles a function. Address order, recursive call ordering, filtered
selections and `protoorder off` do not disable the conversion. `protoorder`
continues to control inference independently.

Arrays, structures, unions, members, other pointer expressions, varargs and
per-call prototype overrides abstain. A byte local of another signedness also
retains the existing spelling. No text search identifies a call: each recorded
position must still contain its recorded expression before its cast is added. A
position that does not (an emitter defect) leaves only that argument uncast.
The inserted text contains no newlines. A result that carries a token map
(`decompile-all --json --tokens`) has each applied cast added to the map
(§9.2, "The token map on the command line"), and the map ships only if it still
rebuilds the edited text.
Structure renaming first adjusts the recorded byte columns. Streamed exports, non-C output and standalone `decompile` do not
reconcile incomplete batches. The worker path still matches
serial output with `--option protoorder off` on both.

**Casts C already performs (unlace `castimplied`).** `is_extension_cast_implied`
hides an extension only when integer arithmetic, or a comparison against an
explicit operand of the same metatype, reads it; for every other reader, and for
any extension at the top of a statement, it answers no. So upstream prints
`memchr(v10,(int)v4,n)` where `memchr` declares an `int`, `v2 = (long)v1;` into
a `long v2`, `return (unsigned long)v1;` from an `unsigned long` function, and
`(long)(int)(unsigned int)(unsigned char)c` for one byte widened to 64 bits. C
performs each of those conversions itself: an argument is converted to its
parameter's type when a prototype is in scope, the right side of `=` to the type
of the left, a returned value to the return type, and a conversion between
integer types depends only on the value converted. With the option
`castimplied` on (the default; `off` restores upstream's rendering), the printer
leaves such a cast out
(`crates/unlace-emit/src/p9_emit/castimplied.rs (ImpliedCasts::drops)`,
asked from `printc/ (PrintC::implied_cast_drops)` by the `CPUI_CAST` arm and
by both extension arms). The IR keeps every CAST op; only the token is omitted,
and the operand is pushed bare, as a `signedness`-dropped cast's is (§9.3).

Only integer conversions are considered: a `CPUI_CAST` between integer types,
or an INT_SEXT/INT_ZEXT the strategy renders as a cast. Consecutive conversions
form a chain whose top is the first one read by something that is not an
integer conversion. The top fixes the type of the whole chain, so a conversion
below it goes when it keeps its operand's value: every value of the operand's
printed C type lies in the conversion's target range (`castimplied.rs
(preserves)`). The operand's C type is taken as known only where the text states
it: a declared variable (the spelling the declaration line wrote), a conversion
that still prints (its target), a conversion this rule leaves out (its own
operand's type, which it preserved), a truncation printed as a cast, a load
`*(T *)p` through a pointer printed with that cast or declared `T *`, and a
subscript `((T *)p)[k]` whose base prints with that cast (the form `castarith`
below gives a load). With `elemptr` on (05-types §5.2), whose declarations
produce subscripts of declared pointers, a subscript `p[k]` of a variable the text
declares `T *`, or of a constant printed as an array name or behind its own cast,
reads a `T` as well (`ImpliedCasts::subscript_base_type`), so the `(int)` a `?:`
arm of `a0[i]` carries is the conversion C performs. So does a subscript of a
global no symbol names that `elemptr` typed, `dat_5068[k]`: the export header
declares it at the one type the function reads and writes it at (`globalref.rs
(Plan::declared_type)`, what `extract_global_objects` writes, §9.9), and a
subscript reads that type's pointee when it is the pointer the base is read at. An
arithmetic operand is not known, because C promotes `a - b` over two
`unsigned char`s to a negative `int` where the p-code wraps; neither is a
constant or a call. Under that rule `(long)(int)(unsigned int)(unsigned char)c`
becomes `(long)(unsigned char)c`: the `unsigned char` value passes through
`unsigned int` and `int` unchanged. A sign change or a narrowing below the top
always stays, as does anything under a pointer or float conversion.

The top itself goes when it is an identity (its operand already has exactly
that C type), or when it is a value-preserving widening whose value flows
straight into one of three places C converts at. The first is an argument of a
direct call whose parameter is type-locked (a declared prototype or a measured
libc signature), spelled exactly as the cast; a trial prototype, a varargs
position, a call carrying a per-call-site prototype override (a resolved format
string closes its varargs into ordinary parameters that way), and an argument
`truncarg` narrowed on purpose are all refused (`castimplied.rs
(trusted_param)`). The second is the right side of a `lhs = e;` statement whose
left side is a local or parameter the printer declared with exactly that
spelling. The arms of `c ? a : b` do not count here: their type is the two
arms' common type, not the destination's (`castternary`, below, handles them).
The third is `return` from a function whose
printed return type is that spelling. The declarations are recorded as the
printer writes them (the header's return type and parameters, each local's
declaration line), so the comparison is on the text C will see. One more
destination counts when `castsign` is on (§9.3): the left side of `lhs = e;`
whose declaration `signedness` re-signed, when the declared type is as wide as
the cast's target (`castimplied.rs (ImpliedCasts::assigns_to)`). A
conversion to an N-bit integer depends only on the value modulo 2^N (C11
6.3.1.3 for the unsigned case; gcc and clang define the signed case the same
way), so `lhs = e;` stores the bits `lhs = (T)e;` stored whatever `e`'s C type
is. Without it, re-declaring `unsigned long v18;` as `long v18;` would bring
back the `(unsigned long)` this rule dropped from `v18 = dat_dd86c << 3;`
because the spellings used to match. An implied
COPY prints as its operand and is looked through (`castimplied.rs
(through_copies)`). `truncarg`'s argument casts and `boolbyte`'s
`(bool)(unsigned char)` are never candidates, and nothing is dropped for an
output language without implicit integer conversions (Rust). The ported
`CastStrategyC` and its pinned decision matrix are unchanged. Pinned by
`tests/stages/castimplied.toml`, and by a compiled round trip
(`unlace-cli/tests/decompile_all_cli/`, `an_implied_cast_round_trips_through_the_printed_c`)
whose functions print the same values with the option off and on, under gcc and
clang.

**Casts the conditional performs (unlace `castternary`).** `iteregion` prints an
assignment diamond as `dest = c ? a : b;`, and each arm keeps the cast the IR
put on it: a table-driven decoder reads `v2 = (s[i] != '=') ? (int)*(char *)(t +
s[i]) : 0;`. The same diamond printed as if/else has no cast, because
`castimplied` leaves the widening out of `v2 = *(char *)(t + s[i]);`. The second
and third operands of `?:` undergo the usual arithmetic conversions (C11
6.5.15p5, integer promotion first), so the conditional converts the `char` arm
to `int` by itself. Leaving one arm's cast out can change the type of the whole
conditional, though: `c ? (long)i : u` is a `long`, while `c ? i : u` is an
`unsigned int` for an `int i` and an `unsigned int u`, and a negative `i` then
reaches the destination as a large positive value. With the option
`castternary` on (the default; `off` keeps every arm cast), the printer asks,
once per conditional, which arm casts to leave out
(`crates/unlace-emit/src/p9_emit/castternary.rs (arm_drops)`,
from `printc/ (PrintC::conditional_arm_drops)` in `emit_block_if_ite`); the
chosen ops are then left out wherever `printc/ (PrintC::implied_cast_drops)`
is asked about them. An arm's cast goes when it is an integer widening that
keeps its operand's value (never a narrowing, a sign change, a conversion from
or to `bool`, an enum, a float or a pointer), when the usual arithmetic
conversions of the two arms give the cast's target type both as printed today
and with the cast left out, and when the conditional is assigned to a variable
declared with an integer type. The conditional then converts the arm to the
target itself, which is the conversion the cast spelled, and keeps its own type
and value, so the assignment stores what it stored before, whatever integer type
the destination has. A destination declared as a pointer (a merged variable
whose other pieces are addresses) keeps its casts. Each arm's C type is carried
as the set of promoted types (`int`, `unsigned int`, and the 8-byte signed and
unsigned integers) it may have (`castternary.rs (value_set)`): exactly one
for what `castimplied` knows the type of (a declared variable, a cast that
stays, a load through a pointer printed with its pointee type), every promotion
its width allows for any other expression, and for a literal the type C gives
the token the printer writes for it (`castternary.rs (literal_type)`, from
`printc/ (PrintC::integer_constant_token)`, which shares the formatting of
`push_vn_explicit_ir`): the base, the suffix, and the first candidate type that
holds the magnitude, so `0xffffffff` is an `unsigned int` and an unsuffixed
`3000000000` a `long`. The conversions must give the target for every
combination of the two sets (`castternary.rs (common)`). When both arms
carry a cast, both go only when the conditional over the two bare operands still
has the target type, else one of them (`castternary.rs (choose)`):
`c ? (unsigned long)a0 : (unsigned long)a1` over `int a0` and `unsigned int a1`
keeps the sign-changing first cast and prints `c ? (unsigned long)a0 : a1`. Only
where `int` is 4 bytes, and only for C output. Pinned by
`tests/stages/castternary.toml` and by a compiled round trip
(`unlace-cli/tests/decompile_all_cli/`,
`a_conditional_arm_cast_round_trips_through_the_printed_c`) over a textbook
base64 decoder and arms of `char`, `unsigned char`, `short` and `int` against
`int`, unsigned, `long` and negative arms, built with gcc and clang at -O0 and
-O2, printing the binary's values with the option off and on.

**Widenings C performs by itself (unlace `castwiden`).** Upstream hides an
INT_SEXT/INT_ZEXT under arithmetic only when the other operand is an explicit
variable of the same metatype (or a constant no wider than `int`), so a widened
`int` beside a loaded `long` prints `((long *)a0)[1] + (long)a1`, beside a
structure field `a0->field_0x8 % (long)a1`, beside a literal `(long)i * 0xc + 7`,
and into a store through a `long` pointer `((long *)a0)[1] = (long)a1;`. With the
option `castwiden` set to `on` (`off` keeps them; `literal`, the default, is
described below), the printer leaves out a 64-bit widening where C's own
conversions give the same type and value. The IR is unchanged; the decision is
made per arithmetic op, once, and cached for the function
(`crates/unlace-emit/src/p9_emit/castimplied.rs (ImpliedCasts::widen_plan)`,
computed by `crates/unlace-emit/src/p9_emit/castwiden.rs (plan)`
and read by `printc/ (PrintC::implied_cast_drops)`).

An operand of `+ - * / % & | ^` qualifies when it is an INT_SEXT or INT_ZEXT
printed as a cast to an 8-byte integer, or a `CPUI_CAST` to one over an operand
`castimplied` left narrower, and the extension is the one C performs on the
operand's printed type: a sign-extension of a signed type, a zero-extension of
an unsigned one (`castwiden.rs (widening)`). Its cast goes when, for every
promoted type the other operand may have as printed, the usual arithmetic
conversions give the operation the same type with and without the cast, and
that type is the cast's own or the cast keeps every value of its operand
(`castwiden.rs (fits)`): C then converts the operand to the operation's
type itself, and an integer conversion depends only on the value it converts.
The other operand's type is the set `castternary` uses, derived from the
printed text (`castwiden.rs (operand_set)`): a declared variable, a
conversion that stays, a literal's C type, a load through a pointer printed as a
declared variable, a cast, a structure field or an element of such a base
(`castwiden.rs (load_type)`), and for a nested arithmetic op the usual
conversions of its own operands after its own decision (`castwiden.rs
(expr_set)`). Anything else is unknown and keeps the cast. Of two widened
operands only the right one's cast goes, so `(long)a * (long)b` prints
`(long)a * b` and the survivor keeps the product 64-bit. An op that reads one
widened value in both slots, `(long)i * (long)i`, keeps both casts: the printer
asks about a cast per reading op, not per slot, so leaving one out would leave
out both and print a 32-bit square. A zero-extension beside a signed 8-byte
operand keeps its cast, because the bare operand would make the operation signed
(`*a0 + (unsigned long)*a1`), and so does every widening a comparison, a shift
or unary minus reads.

Leaving a cast out must not change how C groups the text. The operand prints as
upstream's hidden extension does (`printc/ (PrintC::widen_drops)` pushes the
hidden-function token instead of the cast), which parenthesizes it whenever its
operator binds no tighter than the reader's: `((long *)a0)[1] + (long)(a1 + a2)`
prints `((long *)a0)[1] + (a1 + a2)`, never `((long *)a0)[1] + a1 + a2`, which C
would compute as two 64-bit additions. And since the printer writes `x + (y + z)`
as `x + y + z` (the same associative operator on the right takes no
parentheses), which C groups as `(x + y) + z`, the left operand of `+ * & | ^`
whose right operand is such a chain meets the chain's first leaf in C, not the
chain: its cast goes only when that leaf, as printed, would let it go
(`castwiden.rs (first_leaf_fits)`), so `(long)a + ((long)b + *p)` prints
`(long)a + b + *p` and not `a + b + *p`.

`on` also widens `castimplied`'s destinations for a widening to eight bytes
(`castimplied.rs (ImpliedCasts::converts_exactly)`,
`(ImpliedCasts::fits_dest)`; a narrower widening keeps what `castimplied`
decides): a widening that does not keep its value, `(unsigned long)i` of an `int`, goes into an
assignment, prototyped argument or return declared with exactly its spelling,
because that conversion is the one the cast spelled; a value-keeping widening
also goes into an integer of the cast's width with the other signedness, as
`memchr(a0,0x78,a1)` for an `int a1` does; and a store through a pointer printed
as a declared variable, a cast, a field or an element is such a destination
(`castwiden.rs (store_pointee)`).

With `literal`, the operand beside an integer literal qualifies too. The literal
is an 8-byte constant in the IR, but C types `8` as `int`, so today the cast is
what makes `(long)i * 8` a 64-bit product. The literal is printed with the
suffix of its width, `L` (`LL` where `long` is 4 bytes), or `UL` as the unsigned
value of its bits for an unsigned target (`printc/
(IntegerLiteral::suffix_as_long)`, asked through `printc/
(PrintC::widen_suffix)`), and the cast goes when the suffixed literal has the
cast's type and the operation keeps its type (`castwiden.rs
(literal_suffix)`): `a0 * 0xcL + 7`, `a0 / 3UL`. A negated literal C types as
unsigned (`-0x80000000`, whose C value is 2^31) keeps the cast, because the
suffix would change its value. Only where `int` is 4 bytes, and only for C
output. Pinned by `tests/stages/castwiden.toml` (three passes) and by a
compiled round trip (`unlace-cli/tests/decompile_all_cli/`,
`an_implied_widening_round_trips_through_the_printed_c`) over gcc and clang
builds at -O0 and -O2, printed with each value and compiled with gcc and clang
at -O0 and -O2 (`-fwrapv`, so the 32-bit arithmetic unlace prints as `int` wraps as
the machine's does), all printing the binary's values for negative inputs,
0x80000000..0xffffffff, sums past 32 bits and squares past 2^32, including the
shared, parenthesized and regrouped shapes above.

**Whole-struct copies as assignments (unlace `structassign`).** A compiler copies a
struct with `memcpy` (or inlines the copy, which unlace's copy folds turn back into
`memcpy`), so `*d = *s;` prints as `memcpy(d,s,0x18);`. With the option
`structassign` on (default off), the C printer's call path asks
`crates/unlace-emit/src/p9_emit/structassign.rs (recover)` before it
prints a direct call: a call of `memcpy` (leading underscores ignored) with
three arguments, an unused result and a constant size, whose destination and
source varnodes are both typed as pointers to one and the same struct or union
type (`Rc` identity) of exactly that size, prints as an assignment instead
(`printc/ (push_struct_assign)`). Each side is pushed as the load through its
pointer would be, so the address of a variable prints as the variable
(`v1 = *a0;`), and the right side is pushed first, as `opStore` does. Only the
text changes; the call stays in the IR. This is Hex-Rays' structure-copy
recognition (hexx64 `sub_4C8BB0`), which checks the same size against the
pointee type.

**Narrowings C performs by itself (unlace `castnarrow`).** `castimplied` leaves
a widening out where the destination converts the value anyway, and keeps every
truncation and sign change. So a value narrowed into a destination of exactly
the narrow type kept its cast: `v1 = (unsigned int)a0;` into an
`unsigned int v1` from a `long a0`, `*a1 = (char)a0;` through a `char *a1`,
`toupper((int)a0)`, and `return (int)x;` from a function declared `int`. The
destination performs that very conversion (C11 6.5.16.1p2 for `=`, 6.5.2.2p7 for
a prototyped argument, 6.8.6.4p3 for `return`), and a conversion between
integer types depends only on the value converted and the type converted to
(6.3.1.3), so `T v = (T)e;` stores what `T v = e;` stores whatever integer type
`e` has. With the option `castnarrow` on (the default; `off` keeps every
narrowing cast), the printer leaves such a cast out
(`crates/unlace-emit/src/p9_emit/castnarrow.rs (drops)`, asked
from `castimplied.rs (ImpliedCasts::drops)` and so from
`printc/ (PrintC::implied_cast_drops)`, which the `CPUI_CAST` arm and now the
cast arm of `printc/ (PrintC::op_subpiece_ir)` consult with the op that reads
the value). The IR is unchanged. Three printed forms are candidates: a low
SUBPIECE printed as a cast, a `CPUI_CAST` between integer types, and the
`(T)name` the partial-symbol printer writes when an access reads the low piece
of a wider variable (`castnarrow.rs (drops_partial)`, from
`printc/ (PrintC::partial_cast_drops)` in `push_partial_symbol_ir`, only when
the cast covers the bare name).

The cast goes when two things hold. First, the value lands whole in a
destination whose printed type is spelled exactly as the cast
(`castnarrow.rs (destination)`): a plain `lhs = (T)e;` statement whose left
side is a local or parameter declared with that spelling, also inside a comma
condition, but not an arm of `c ? a : b` and not the compound literal a stack
view or a byte-wise store writes (`castnarrow.rs (plain_statement)`); a
store through a pointer printed with that pointee, as `castwiden` finds it
(`castwiden.rs (store_pointee)`), but not a bitfield store or a stack-view
`__builtin_memcpy`; a direct call argument whose parameter is type-locked
(`castimplied.rs (trusted_param)`, which refuses trials, varargs
positions, per-call-site overrides and `truncarg` arguments); or `return` from a
function whose declared return type is that spelling. Implied COPYs are looked
through. Second, the target is a plain integer (not `bool`, not an enum) and the
operand prints as an integer (`castnarrow.rs (integer_operand)`): a
declared variable, including one of an unknown type the printer spells as an
integer, a cast, a load through a typed pointer, an integer expression whose
operands are all such (`castwiden.rs (operand_set)`), or a shift of one,
which has its left operand's promoted type. For a piece of a variable, the
variable must be declared with exactly its own type. A constant, a call, a
pointer or a float operand keeps the cast, since C would not convert it
implicitly or would warn. Anything else that reads the narrowed value keeps the
cast too: `v = (unsigned int)a + b` converts `a` before the addition, a
comparison and a conversion over it depend on its narrowed type, and a
destination of another spelling (`*a1 = (int)a0;` through an
`unsigned int *a1`) is left as it is. Only where `int` is 4 bytes, and only for
C output. Pinned by a compiled round trip
(`unlace-cli/tests/castnarrow_round_trip.rs`) over gcc and clang builds at -O0 and
-O2 of `castnarrow_x86_64.c`, printed with the option off and on and compiled
with gcc and clang at -O0 and -O2, each build computing what the source computes
for every input.

**Casting an output.** `coreaction_casts.rs (Funcdata::cast_output)` compares
the *token* type the operator naturally produces — `coreaction_casts.rs
(get_output_token)`: COPY/PTRADD echo the input, arithmetic takes the
promoted meet of its inputs, shifts take the shiftee (bool→int), LOAD reads
through the pointer, PTRSUB/SUBPIECE/PIECE walk composite geometry, default is
the opcode's local output type — against the declared type of the output
HighVariable. An implied output is usually just retyped in place; an explicit
one gets a CAST (or a `PTRSUB #0`, by the same struct-offset-0 test) inserted
*after* the op, splitting the output into a fresh implied unique. A type-locked
implied value that is not feeding a RETURN forces the cast even when the
lattice would allow silence — the user's declared type must stay visible.
A LOAD's token, and the type a STORE asks of its value, is the pointee of the
address; when that pointee is a synthesized structure's pointer to its own
incomplete shell (`structsynth nest`, chapter 05), both take the pointer to the
completed structure instead (`coreaction_casts.rs (resolve_self_pointer)`), the
same type the lattice gave the value, so no cast is printed between a node and
the link it was loaded from. A CALL or CALLIND whose own output type says
nothing (an unlocked callee this caller took no statement from) takes as its
token the return its callee stated to `callrettype` when the caller refused or
withdrew that statement and keeps the result as the other class, an integer
beside a pointer, or holds a float statement's result as a float or raw bytes
(`callrettype.rs (refused_token)`, chapter 04): the listing declares that
return, so the caller prints the conversion (`v1 = (long)sub_eecc(a0,v3)`)
instead of an assignment C rejects or pointer arithmetic it would scale, and
stores a float through a `float *`. (unlace `floatbits.rs`) Before any of that, a
call to a callee whose float return is the bits of its float-register input
(chapter 05), whose output the caller holds as an integer of the float's width
in another register than the callee returns in (what the call left there),
takes the float as its token (`floatbits.rs (held_bits_token)`), so the
cast it gains prints as a reinterpretation of the bits, where C would convert
the value.
An unlocked callee recovered returning more of the register than the call's
output holds (`voidret.rs (narrowed_call_result)`, chapter 04: a 64-bit
`unsigned long` whose caller compares only `eax`) gets its truncation
spelled where the expression the output is printed in uses its sign or width:
an extension, an ordering, a right shift, a division, a conversion to a float,
an equality with a variable or a negative constant, or any equality or
zero-extension after arithmetic that C would carry past the narrow value; a
zero-extension casts to the unsigned word, so `(unsigned int)z32m(a0) + 1 ==
a1` wraps the sum at 32 bits as the binary's `add $1,%eax` does.
`coreaction_casts.rs (Funcdata::cast_narrowed_call)` makes the call write the
callee's whole return, typed as the callee states it, into a fresh implied
unique, and the output a CAST of it, so `(int)z32m(a0) == a1` prints where
`a1 == z32m(a0)` compared a sign-extended `a1` with the zero-extended result
that the binary compares in 32 bits. A result tested for zero, or assigned to a
variable that the assignment converts, keeps the plain call. Over the decbench
binaries most of these are `(int)f(..) == -1` beside a callee recovered
returning 8 bytes.

**Union edges.** A value whose data-type still `needs_resolution()` (a union,
or a pointer to one) is resolved per read/write edge: `coreaction_casts.rs
(Funcdata::cast_resolve_union)` consults the per-function resolution cache and,
on a miss, runs the inference-time scorer once more (`resolve_in_flow`) — the
same last-chance the C++ takes. A resolved pointer edge materializes as a
`PTRSUB #0` carrying the chosen field; a resolved implied value is marked
`implied_field` so §9.2 renders `<def-expr>.field`. Two adjustment passes
(`cast_try_resolution_adjustment`, `cast_try_resolution_copy`) record a
compatible field choice instead of casting when one exists, so unions prefer
field syntax over cast syntax.

**Pointer arithmetic in pointer terms (unlace, `castarith`).** A pointer plus a
constant byte offset reaches this pass as a plain `INT_ADD` whenever chapter 05
could build no `PTRSUB` or `PTRADD` for it: a `void *` base has no field at the
offset and no element size, and a typed base whose element is not the access
width has neither either. The rules above price an `INT_ADD` as integer
arithmetic, so the default arm casts the pointer to `long` on the way in and
the output arm casts the sum back to a pointer on the way out, and a 4-byte
read at `+0xac` prints `*(unsigned int *)((long)a0 + 0xac)`, two casts for one
read. With `option castarith` on (the default, C output only) the driver hands
every such `INT_ADD` to `crates/unlace-emit/src/p9_emit/castarith.rs
(rewrite)` right after the PTRADD/PTRSUB repairs, so a sum that a repair has just
demoted is seen too, and before any input or output of the op is cast.

`castarith.rs (plan)` accepts it when one input is a non-constant whose
read-facing type is a pointer into a byte-addressed space, the other is a
constant, and the sum is used as a `T *`. When a lone LOAD reads through the
sum, or a lone STORE writes through it, `T` is the value it moves, which is the
type the LOAD/STORE input cast would otherwise have recast the pointer to
(`castarith.rs (access_type)`); the sum's own pointee takes precedence when
it is the same type or an integer of the same width, so the pointer keeps the
spelling the old output had. Any other use takes the sum's own pointee, and a
`void` pointee counts in bytes (`char`) only for a value that stays inside the
function (`castarith.rs (stays_in_function)`): a call argument or return
value carries its type to the whole-program prototype votes of chapter 04, which
must not learn a `char *` the analysis never derived. `T` must be a scalar or a
pointer whose size equals its aligned size. When the offset, read as a signed
constant, is a whole number of `T`s, the op becomes `PTRADD(base, #k,
#sizeof T)` with `k` typed as a signed pointer-sized integer, so a negative
offset is a negative index.

The base is cast to `T *` by a new implied `CPUI_CAST` inserted before the op,
with two exceptions. A variable whose own type is its read-facing type and whose
printed declaration (a parameter's prototype type or a local's declared type,
`crates/unlace-emit/src/p9_emit/printc/ (declared_variable_type)`,
the lookup the switch printer uses) points at `T` or at an integer of `T`'s width
is used bare (`castarith.rs (declared_as)`), so the declaration a reader
sees scales the index the same way; a float element never counts, because
converting it changes the bits. An implied CAST read only by this op is
retargeted to `T *`, the way the input machinery above retypes a cast rather
than stack a second one. An implied CAST that other ops read too is left alone,
and the new cast reads that cast's input instead, when the input is an integer
or a pointer (`castarith.rs (implied_cast_source)`): both casts only
reinterpret the same pointer-sized bits, so `*(uint1 *)(a0[1] + 10)`, whose
integer `a0[1]` the integer form converted to a pointer and straight back,
becomes `((uint1 *)a0[1])[10]` and not `((uint1 *)(unsigned long *)a0[1])[10]`.
The printer then renders the `PTRADD` like any other (§9.2, §9.5):
`((unsigned int *)a0)[0x2b]` under a dereference, and
`&((T *)p)[k]` as a value, or `(T *)p + k` with `arraynotation off`, so the one
spelling decision stays with that option.

The computed value is unchanged: `k * sizeof(T)` is the original offset, the
base is converted pointer to pointer with no integer in between (or, under a
shared cast, from the integer the integer form converted too), the element
is the access width, C's `sizeof` of the printed `T` is that same width, and
the printed index reads back as `k`. The `sizeof` condition is why an enum
element keeps the integer form (`castarith.rs (plan)`). unlace prints every
enum as a plain `enum`, whose size C leaves to the implementation (an `int`
under gcc and clang), while a packed enum, one compiled with `-fshort-enums`,
or a C++ `enum class : uint8_t` is 1 or 2 bytes in the binary, so
`((color *)p)[3]` would read 12 bytes past `p` instead of 3. For the same
reason the element must be a type the target's data model names at exactly its
width (`castarith.rs (c_sizeof_is_size)`): an integer of a width the model
has, a one-byte `bool`, a `float` or `double`, or a pointer of the model's
pointer size. A `long double`, whose `sizeof` is 16, 12 or 8 by target, and a
16-byte integer keep the integer form. The index condition is why a negative
index of 2^31 elements or more keeps the integer form too. C gives the literals `0x80000000` through
`0xffffffff` the type `unsigned int`, so `-0x80000000` is +2^31 and
`((long *)a0)[-0x80000000]` would index forward. The integer form's byte offset
is then at least 2^32 in magnitude for any element wider than a byte, a `long`
literal that negates correctly. A positive index keeps its value whatever type C
gives the literal. A one-byte element's offset in the unsigned range is misread
by the integer form as well; that is how the printer spells a negative constant,
and this rule leaves it as it was. The integer form stays wherever the printed C could
otherwise convert a value or cost a cast. An offset that is not a whole number of
elements (`*(unsigned int *)((long)a0 + 0x6a)`), a variable index, an aggregate,
enum or padded element, and a word-addressed space keep it. So does a sum read as an
integer (integer arithmetic on it, a store of it into an integer slot, or an
assignment to a variable declared as an integer, where the pointer form costs
more casts than the integer form), and an address several LOADs or
STOREs share, since only a lone access fixes the element. A STORE of a value
whose defining op the pass has not reached keeps it too, because that op's own
output cast may still retype the value (a float operation's result becomes
`float`) and an integer element would then convert it; it is accepted only when
the opcode fixes the kind, float arithmetic for a float element and integer
arithmetic for a non-`bool` integer one (`castarith.rs
(store_value_settled)`). Finally, a constant that names a global keeps it, and
so does an address-like constant beside an integer that was cast to a pointer:
`table[i]` compiles to the same `INT_ADD`, with the table as the constant and the
subscript as the "pointer" (`crates/unlace-bandb-core/src/p5_types/ptrfromuse.rs
(constant_may_be_global_base)`). A record base keeps `p->field` wherever the
offset lands on a field, because chapter 05 already made that access a `PTRSUB`.
An offset where the record has no field is still an `INT_ADD` here and is
converted like any other: a read past the record's extent
(`((unsigned int *)teb)[0x410]`, `0x1040` bytes into a TEB32 that ends before
it) or inside a field (`((int *)&a0->field_0x10)[1]`, the upper half of an
8-byte field). Upstream Ghidra prints the integer round trip. Pinned by
`tests/stages/castarith.toml` and by the compiled round trip
`a_pointer_plus_whole_elements_round_trips_through_the_printed_c` in
`crates/unlace-cli/tests/decompile_all_cli/`.

The rewrite only removes ops: the integer form's two casts become one or none.
That can move one structuring decision. The tail
duplication passes of chapter 08 (`gotoreduce`, `crossjumprevert`)
run after this pass and bound the tail they copy by its op count, `CAST`s
included, so a tail that was just over the bound can fit after the rewrite, and
a `goto` to it becomes a duplicated `return` marked `// return-dupe`. The
duplicate computes what the goto reached. It is rare: when this shipped, 4 of
75,296 functions over 201 binaries changed their control flow, all of them this
way and all through `gotoreduce`'s return-tail-with-a-call pass, and with
`option gotoreduce return` both arms printed the same `goto`s.

The JSON surface loses a little provenance: a subscript is a surround token and
carries no op, as for every native subscript, so an instruction whose only
printed ops were the add and the access through it maps to no line in
`line_mappings` and drops out of its variable's `addresses`.

**A variable index and a byte-pointer difference (unlace, `castindex`).** The
same `INT_ADD` reaches this pass when the addend is a variable, and an `INT_SUB`
of two pointers reaches it as integer arithmetic too: the default input arm
converts both operands to the signed integer of their width. An array walk
through a `void *` base prints `*(long *)((long)v7 + v19 * 8)` and the length of
a `char *` span prints `(long)v24 - (long)v14`. With `option castindex` on (the
default, C output only), the driver hands each `INT_ADD` that `castarith` left
alone to `crates/unlace-emit/src/p9_emit/castarith.rs
(rewrite_index)`, and asks `castarith.rs (pointer_difference)` about each
`INT_SUB`; the two options act on disjoint ops (a constant addend or a
variable one), so either can be flipped alone.

`castarith.rs (plan_index)` accepts an `INT_ADD` of exactly one
pointer-typed operand and one non-constant, and chooses the element `T` exactly
as `castarith` does (`castarith.rs (element)`), with every refusal that
choice makes. The addend is taken apart by `castarith.rs (scaled_index)`:
when it is an implied `x * S` or `x << s` that only this add reads and `S` is
`sizeof(T)`, the op becomes `PTRADD(base, x, #S)` and the scaling op is
destroyed; when `T` is one byte, the addend itself is the index, whatever it
computes. Any other scale keeps the integer form (a 16-byte record read at 8
bytes, `p + i * 16 + 8`, has no element that divides it, and a record is not
invented here). The scaling op must already have been cast, and the index must
be an integer of the pointer's width that is not an enum and not a cast the
pass inserted (`castarith.rs (integer_index)`). An implied `SEXT`/`ZEXT`
as the index prints bare under the `PTRADD` (`is_extension_cast_implied` has
always treated a `PTRADD` reader so), which is C's own conversion of the
subscript: the extension-input rule above has already cast the input to the
signedness the extension needs, so `p[i]` of an `int` sign-extends and of an
`unsigned int` zero-extends, as the binary does. A sum that is itself another
pointer's subscript is an integer and keeps the form
(`castarith.rs (subscripts_another)`). The base is chosen by `castarith`'s
rules.

The rewrite happens only where it saves a cast, counted part by part against
the integer form: the index's extension (`castarith.rs (extension_saved)`),
the base (`castarith.rs (base_saved)`: a base declared as a `T *` saves its
`(long)`, a cast base costs what `(long)` cost, and a base that is an integer
the pass already cast to a pointer cost the integer form nothing), and the sum
(`castarith.rs (sum_saved)`): a lone LOAD or STORE through it always saves
the conversion back to a pointer, while a value is counted only when every
reader takes it with no cast of its own. That question is the pass's own
input-cast rule for a sum that keeps its type, and `castStandard`'s `void *`
rule for a `void *` stepped in bytes. So `(unsigned long *)((long)v4 + v1)`
copied into an `unsigned long *` keeps its form, where the subscript would only
trade one cast for another.

`castarith.rs (pointer_difference)` accepts an `INT_SUB` whose operands
are both pointers to the same one-byte integer type (after typedefs), neither a
constant, and whose result is an integer of the pointer's width. The pass then
leaves both operands uncast, and casts the result against the signed integer of
that width, which is the token the two `(long)` operands produced and the type
`ptrdiff_t` that C gives `p - q`, so the result's own cast (`(unsigned
long)(v8 - v18)` where it is compared unsigned) is decided exactly as before.
C's `p - q` of two `char *` is their byte difference, the value the integer
form computes. Wider pointees keep the form, because their element difference
is not the byte difference (`((long)v28 - (long)v30) >> 3` stays); so do two
different byte types and `void *`, which C does not subtract. An operand the
pass already cast is counted as `castInput` would have spent it
(`castarith.rs (operand_saved)`), and the difference keeps the integer
form unless the two operands together save a cast. Every printed value is
unchanged: the index is the element count the integer form scaled, C scales it
by the same `sizeof`, and the difference and its type are C's own. Upstream
Ghidra prints the integer round trips. Pinned by `tests/stages/castindex.toml`
and by the compiled round trip
`a_variable_index_and_a_byte_pointer_difference_round_trip_through_the_printed_c`
in `crates/unlace-cli/tests/decompile_all_cli/`; `castindex off`
prints byte-for-byte what the build without it prints.

**Repairs and failure mode.** Late type propagation can invalidate the pointer
model a PTRADD/PTRSUB was built on; the driver demotes them back to raw
arithmetic (`cast_fixup_ptradd` undoes the scaling; `cast_fixup_ptrsub`
becomes COPY or INT_ADD) rather than print a field access into the wrong type.
The fit test for a PTRSUB off a spacebase
(`crates/unlace-bandb-core/src/p6_variables/funcdata_spacebase.rs
(Funcdata::is_ptrsub_matching_scope)`, shared with `RulePtrsubUndo`) looks the
offset up in the scope the spacebase selects, as upstream `TypeSpacebase::getSubType`
does: the global symbol table for a global reference, the function's frame map
for the stack. A reference into a mapped global therefore keeps its symbol and
field (`mapped_samples[i & 3].imag`, `&g_recs[0x30]`) instead of falling back
to the absolute address, which recompiled C would read from the wrong place.
The upstream LOAD/STORE pointer diagnostics (`checkPointerIssues`) are
warnings-only in C++, and in unlace the hook `coreaction_casts.rs
(Funcdata::cast_check_pointer_issues)` is a faithful no-op — a missing
diagnostic comment, never a changed expression. Apart from the narrowed
call arguments above, including the open 32-to-64-bit case, when the cast
strategy loses the failure is cosmetic: a spurious `(int4)` token or a missing
one —
the computation is unchanged, and the upstream console knob
`option nocastprinting` suppresses every cast token at print time without
touching the inserted ops.

Indirect ABI parameters retain their source value type in C
(`indirectargs.rs`, always on). A parameter marked as indirect storage — one the
locked prototype declares by value but a cspec `convert_to_ptr` or `pointermax`
rule passes through a hidden pointer — represents a value carried by a
pointer, unlike an ordinary pointer parameter. Direct and indirect calls render
a dereferenced argument, using the existing member/array notation when
possible, so `&v` collapses to `v`. Function pointer declarators and callee
parameters use the pointee value type. In the callee, the ABI input pointer
stands for the address of that C parameter: a bare read prints `&v`, while a
field access, load or store through it prints the value itself (`v.f`, `v`)
rather than `(&v)->f`. If that input belongs to a mutable pointer variable, a
distinct pointer local is initialized to the parameter address and subsequent
pointer updates use it. This changes no register, stack, copy-extent, or
memory-effect recovery. Rendering follows the locked source prototype:
required by-value storage is a callee-owned copy. A caller that deliberately
passes aliased storage is still shown passing a copy, so callee writes through
that ABI pointer are not reflected in the caller's C. Ordinary pointer
parameters retain aliasing. Array parameter types keep their ABI pointer view;
C adjusts array parameters to pointers, so they do not denote by-value objects.
Upstream Ghidra prints the ABI pointer everywhere (parameter `T *v`, argument
`&local`, function pointer `(T *)`).

## 9.2 PrintC

**Three layers.** The C back-end is a stack of three components in this
folder: the token emitter `crates/unlace-emit/src/p9_emit/printc/
(PrintC)` (the `c-language` capability, the registered default), the RPN
expression driver it embeds (the `PrintLanguage` machinery — its pure data
model and decision function live in
`crates/unlace-emit/src/p9_emit/printlanguage.rs`, the driving
methods in `printc/`), and the low-level emitters in
`crates/unlace-emit/src/p9_emit/prettyprint.rs`: a line-breaking
`EmitPrettyPrint` wrapping either the plain-text `EmitNoMarkup` (the
byte-exact datatest path) or the XML `EmitMarkup` (the Ghidra-client path).
The whole-document entry is `printc/ (PrintC::doc_function_full)`, driven by
`crates/unlace-decomp/src/infra/decompile_drive.rs` after analysis
completes.

**A render that panics.** The architecture owns the printer, and a render needs
the printer mutably while it reads the rest of the architecture, so every render
runs inside `crates/unlace-middle/src/infra/architecture.rs
(Architecture::with_print)`, which lends the printer out and moves it back. It
moves back on every exit, a panic included: the printer is first cleared of the
partial document by `printc/ (PrintC::clear)` (the emitter's indent and paren
levels and pending brace, the RPN stacks, the pushed mods and scopes, the scoped
`Funcdata` pointer, unflushed end-of-line warnings, the declared locals and
pointer-argument record, and a markup back-end, which returns to plain text),
keeping every option; its printing modifiers go back to the ones in force when
the render began; then the panic resumes. Upstream `docFunction` catches, calls
`clear()` and rethrows the same way, but its `clear()` takes the modifiers from
the bottom of the pushed stack, which misses a modifier saved and set without a
push: a panic while a load's pointer prints under `print_load_value` would
leave it on, and every later function would drop the `&` from its array
element addresses. A batch that contains a
render panic as that one function's error record
(`crates/unlace-console/src/project.rs (decompile_pulled)`, serial or
inside a `--jobs` worker) therefore renders every later function with the
printer settings the run configured (`indentincrement`, `arraynotation`,
`truthycond`, ...), not a default printer's. The test-only
`UNLACE_RENDER_FAULT=<addr>` (`crates/unlace-emit/src/p9_emit/renderfault.rs`)
panics the render of the function at that entry just after its opening brace.

A HighVariable linked to a local Symbol is classified for declaration emission
by that Symbol's category. A linked parameter whose name belongs to the
prototype is emitted only in the signature. A later register local may have
the same storage while carrying a different Symbol, so storage containment
cannot override an existing link. Otherwise the input can be declared again
under a suffixed local name and its entry checks read an uninitialized object.
HighVariables without a recorded link retain the storage-based fallback.

**The document walk.** `printc/ (PrintC::emit_function_document)` emits, in
order: the function's header warning comments (§9.4), the prototype (return
type from the recovered proto, else `void`; parameters with their declared or
default names; `, ...` for varargs), the open brace, one declaration line per
named local (§9.3), and then the body — a recursive walk of the structured
block tree S8 produced, `printc/ (PrintC::emit_block_graph)` dispatching each
node by block type: basic/copy blocks emit their statement list; condition
nodes glue two clauses with `&&`/`||` inside parens; if-nodes print
`if (cond)` with a *pending-brace* mechanism so an else-clause consisting of a
single if collapses to `else if` — unless a goto label or comment forces the
brace; while-do nodes render `while (cond)`, or a `for (init; cond; iter)`
header when the loop carries the recovered initialize/iterate statements
(`printc/ (PrintC::emit_for_loop)`); do-while and infinite loops, switches
with their case labels (`printc/ (PrintC::emit_block_switch)`), goto blocks,
and — when the S8 `iteregion` pass marked an assignment diamond — the ternary
render `dest = cond ? a : b` (`printc/ (PrintC::emit_block_if_ite)`), or —
when the S8 `iteboolean` pass marked a short-circuit `0`/`1` select — the
boolean-assignment render `dest = ( cond );` / `dest = !( cond );`
(`printc/ (PrintC::emit_block_if_bool)`; checked first, so the more specific
form wins when both marks are present). Both re-derive their S8 match from the
addl-flag on the condition's `CBRANCH` and emit the condition through the same
`ONLY_BRANCH` renderer the `if (...)` header uses, so the condition's
parenthesization, short-circuiting and any comma-expression side effects are
identical to the `if` form they replace.

The `infloopstyle while|do` option controls unconditional C loop spelling.
By default an infinite-loop node emits `while (true) { ... }`; `do` restores
`do { ... } while (true);`. A constant true condition has no side effects,
so both spellings execute the same body and preserve `break`, `continue`,
returns, and loop-head labels. Conditional do-while nodes retain their bottom
test, and Rust output retains `loop { ... }`. The option parser lives in
`crates/unlace-emit/src/p9_emit/infloopstyle.rs`.

Every non-default switch arm emits its recovered numeric label even when the
arm has no p-code op available as a token-markup anchor. Such labels use the
same switch-width, signedness, and integer-format rules as op-backed labels,
but are emitted as plain syntax with no fabricated `opref`; `default:` remains
an unvalued label.

Native jump-table labels use the signedness of the emitted selector's integer
type, falling back to the BRANCHIND input's read-facing type for an expression.
Label values are masked to the BRANCHIND input width, discarding bits retained
from a widened normalization intermediate. Thus a signed two-byte selector
with a recovered label `0xfff3` emits `case -0xd:`, while an unsigned selector
keeps `case 0xfff3:`. This applies to byte and wider integer selectors too:
positive high-bit labels cannot match a signed byte or short after C integer
promotion. Synthetic lowered switches retain their recorded label signedness
and the existing `loweredswitchexact` selector-type and cast reconciliation.
The Rust back-end's `match` arms take their value, width and signedness from
the same decision (`printc/ (switch_case_label)`), so a `match` on an `i16`
selector emits `-0xd =>` where it once printed `0xfff3 =>`, a pattern rustc
rejects as out of range for `i16`, and a sign-extended `i16` selector no
longer carries the widened `0xfffffff3`.

**(unlace) Dynamic ARM LSL in C.** ARM register-controlled `LSL` uses the low
eight bits of its count, so counts 32 through 255 must produce zero for a
32-bit value. C makes a shift by 32 or more undefined. The selector and
repeatability proof live in
`p9_emit/armregistershift.rs (plan_arm_register_lsl)`; the C printer emits
the plan as a guarded conditional. It preserves the lifted count expression,
compares its unsigned same-width cast with the shifted value's bit width, and
casts the shiftee to unsigned so a valid 31-bit shift is defined. When the
original result type is signed, the true arm is cast back to the signed width
and the false arm is signed zero, preserving consumers such as signed compare
and arithmetic right shift. The expression is not changed to `count & 31`: with
the existing ARM low-byte mask, count 256 still shifts by zero and count 288
still produces zero. When this guard applies, the C in-place compound-assignment
shortcut is declined so the guarded expression stays on the right-hand side of
an ordinary assignment. The rewrite applies only to the C back-end, ARM targets,
and non-constant 32-bit LSLs whose input expressions can be emitted twice
without repeating effects. Volatile values are rejected even when unwritten
because they can print as direct reads. Implied values are accepted only when
their definitions recursively use the listed pure operations; an explicit
written value can be reused by name after its defining statement has materialized
it, including a call or load result. Other architectures, constant shifts, and
non-repeatable ARM inputs keep their existing output. Under `regnarrow` (chapter
[03](03-ssa-and-simplification.md)) a count that is the implied zero extension of
an unsigned narrow value prints as that value, since the guard already casts it
and the shift reads it the same (`(unsigned int)v4 < 32u ? (unsigned int)1 << v4 :
0u` where a narrowed counter printed `(unsigned int)(unsigned int)v4`;
`unsigned_extension_source`). The 12-byte reproduction
and emitted-form checks are in `tests/stages/arm-register-shift.toml`; signed
comparison and ASR consumers are in
`tests/stages/arm-register-shift-signed.toml`.

The guard is omitted when the count's non-zero mask is below 32, since the
count then cannot reach 32: a count masked by `0x1f` or less, or a right shift
that leaves at most five bits (`word >> 0x1b`). The shift still prints through
the unsigned conversion and the signed result cast, with each operand once, so
the repeatability proof is not required. Option `armshiftguard` (P9,
cast-policy, default `on`) controls the unproven counts: `off` prints them the
same plain way, `(uint4)x << (count & 0xff)`, which matches ARM only for counts
below 32 and drops the conditional's branch from the control-flow graph. Both
cases are pinned in `tests/stages/armshiftguard.toml`.

**(unlace) Fixed ARM LSL with a signed operand in C.** A constant-count 32-bit
`INT_LEFT` still computes the low 32 bits when its declared operand is signed.
C11 instead makes a negative signed shiftee or signed overflow undefined,
including when the function converts the result to unsigned on return.
`p9_emit/armconstantshift.rs (plan_arm_constant_lsl)` selects ARM shifts
with a constant count below 32, equal four-byte input/output widths, and a
signed integer or signed enum shiftee. The C printer casts that operand to
`uint4` before the shift, preserving locked declarations. If the output type
is signed, it casts the whole unsigned shift back to `int4` to preserve signed
comparisons and arithmetic right shifts. That signed conversion and negative
arithmetic right shift retain C11's implementation-defined semantics, as in
the register-count renderer; GCC and Clang implement the ARM interpretation.
Each operand prints once, so a call result or volatile load needs no
repeatability restriction. Signed compound assignment is declined so this
conversion remains on the assignment's right-hand side. Unsigned shiftees,
other widths, out-of-range constants, other architectures and other output
languages retain their existing rendering. Count zero is ordinarily removed
before emission. The repair runs only under option `armconstshift` (default
off, and kept out of the `aggressive` preset): firmware tests nearly every
register flag with a sign-bit shift such as `x << 0x18 < 0`, and the defined
form `(int)((unsigned int)x << 0x18) < 0` adds a cast pair to each one, so the
shipped default keeps the shorter spelling. `tests/stages/arm-constant-shift.toml`
pins the unconverted default pass and the casts and signed consumers with the
option on; `unlace-cli/tests/arm_constant_shift.rs` compiles the unchanged bodies
as C11 at `-O0` and `-O2`, with and without UBSan, and compares counts 0, 1, 2,
3 and 31 against an independent unsigned 64-bit model truncated to 32 bits.
The runtime checks cover both return signs, ASR, signed comparisons, a stored
result, a repeated shift in a loop, a signed call result, a volatile load and
variable-count controls.

A whole four-byte signed mapped symbol printed by an implied volatile-read
annotation also qualifies, even when the userop output metadata is unsigned.
The planner follows only the `NO_OPERATOR` annotation form and requires an
exact whole-symbol type match; it preserves the single volatile read. Runtime
signed-comparison probes pass the shifted result to a typed comparison helper
so the comparison cannot canonicalize the shift into signed multiplication.
Defining signed multiplication on overflow is outside this repair.

**(unlace) Fixed 64-bit shifts in C — `option armconstshift all`.** The value
`all` extends the ARM repair above to every architecture's fixed 64-bit left
shift whose count is below 64 and whose operand prints as signed, including an
implied sign extension of a narrower value. It computes through an unsigned
64-bit C cast that keeps the complete input, extension included, and converts a
signed output back after shifting so signed readers retain their
interpretation: `(long)((unsigned long)(long)x << 0x1f)`.
`crates/unlace-emit/src/p9_emit/constantshift.rs (plan_fixed64_lsl)`
plans it and shares ARM's fixed-shift emitter, so each operand appears once and
the IR and other readers are unchanged. The planner asks the printer for the
operand's declared local type, since the printed signedness decides whether C
shifts a signed value; the printer indexes its declared locals for that lookup.
When the known bits prove the signed result nonnegative and representable, the
compact form stays. Dynamic and out-of-range counts, other widths, unsigned
operands and other output languages keep their rendering, and `on` remains the
ARM-only repair. Like `on`, `all` is off by default: it adds a cast pair to every
scaled 64-bit index and sign-bit test. `tests/stages/wide-shifts.toml` pins the
default spelling and the converted one on x86-64, AArch64, PowerPC64 and MIPS64
objects from `tests/fixtures/wide-integer-emission/`; `unlace-cli/tests/wide_shift_emission.rs`
executes the emitted C at O0/O2 under UBSan over signed boundary bit patterns.

**(unlace) Wrapping widened additions — `option wrapadd`.** A four-byte addition
whose result a wider sign extension observes, such as MIPS `addiu` or RISC-V
`addw` feeding a 64-bit register, wraps at 32 bits on the machine. Printed as
`(long)(a + 1)` over signed operands, the C addition overflows an `int` instead,
which is undefined: UBSan reports it and a compiler may compute the sum at 64
bits. With the option on,
`crates/unlace-emit/src/p9_emit/widenedadd.rs (plan)` finds such
an `INT_ADD`: a four-byte output, operands that print as signed four-byte
integers (or one of them a four-byte literal), and a bounded COPY/CAST reader
chain into a wider `INT_SEXT` whose value reaches a return, a store or a
comparison. The printer then adds the left operand's unsigned conversion and
restores a signed result: `(int)((unsigned int)a + 1)`. Each operand prints once
and the IR is unchanged. The conversion is the addition's own spelling, so a sum
printed inline at several readers is converted at each of them, and a compound
`x += 1` prints as `x = (int)((unsigned int)x + 1)`. Address-only uses and
library lengths keep their pointer and domain handling, and a U-suffixed literal
already makes the addition wrap. Only the top-level addition is repaired: an
operand keeps its own spelling, so in `(int)((unsigned int)(a + b) + c)` the
inner `a + b` can still overflow. A subtraction of two values (`INT_SUB`), a
product, and a sum that reaches its sign extension through a phi or is only
zero-extended keep their signed form. The option is off by default because the
casts land on every widened int sum, loop counters included: over 441 x86-64,
AArch64, ARM, PowerPC64, MIPS64 and RISC-V 64 binaries it adds about 1.3 casts
per 1,000 output lines (5.7 on MIPS64, 4.2 on RISC-V 64, under 0.3 elsewhere).
`tests/stages/wrapadd.toml` pins both spellings on x86-64, AArch64,
PowerPC64 and MIPS64 objects from `tests/fixtures/wide-integer-emission/`, and
`unlace-cli/tests/wrap_add_emission.rs` executes the `on` output at O0/O2 under
UBSan at `INT32_MAX` and `UINT32_MAX`.

**Every label labels a statement.** Label placement in the printed C is valid
C99/C11/C17 and does not rely on C23. In those dialects a label is part of a
labeled statement, so `case 2:`, `default:` or `label_10ad:` directly before a
closing brace is a syntax error ("label at end of compound statement"). The shape arises whenever the labeled code prints nothing: a switch
arm whose jump-table entry is a branch-only block that leaves the switch, a
`default:` that is also a goto target at the end of the switch, or a goto target
that is only the jump back to a loop head or the join before a closing brace.
The emitter keeps a record of whether a label was the last thing printed
(`crates/unlace-emit/src/p9_emit/labelstmt.rs`, held on the emitter
state so both the plain-text and the markup leaf see it): the case, default and
goto label writers set it, and starting a statement or opening a brace clears
it, while a comment does not. The last arm of a switch that still ends on a
label gets `break;` (`printc/ (PrintC::emit_block_switch_c)`), which leaves the
switch exactly as falling off its end does. Any other closing brace reached
with the record set, including a loop body's and the function's own, first
prints the null statement `;` on its own line. A label followed by another
label, a statement, or a nested block is untouched, so output that was already
valid does not change. The Rust back-end (§9.6) needs no counterpart: it prints
labels as comments and an empty arm as `N => { }`. The ARM and x86-64 shapes are
pinned by `tests/stages/labelstmt-arm.toml` and
`tests/stages/labelstmt-x64.toml`, and the unlace-cli round trip
`emitted_label_statements.rs` compiles the printed functions with
`-std=c11 -pedantic-errors` and checks that they behave like their source.

**Pending-brace ownership.** The `else if` collapse is a *lazy* brace. An
if-node that is itself the else-clause of its parent registers a brace with the
emitter (`printc/ (PrintC::emit_block_if)`); the brace opens only if
something forces a line break before that clause prints its own `if (` header —
a statement in the clause's condition block, a goto label, or a comment. If
nothing does, the frame cancels its own registration and the header prints on
the `else` line, giving `else if`. The cancel decision belongs to the
*registering frame*, not to whoever happens to be printing when the emitter's
shared slot is non-empty: a clause's condition block can itself lead with a
whole nested if-statement (S8 folds a run of sibling guards into one `BlockIf`
whose condition component is a `BlockList` of the earlier guards), and that
nested frame must let the ancestor's brace fire instead of consuming it. This
mirrors upstream's pointer-identity test (`emit->hasPendingPrint(&pendingBrace)`
against the frame's own object) and is not cosmetic: a nested frame that
cancels the ancestor's brace renders *itself* as the `else if` and leaves the
real clause's `if` header on a fresh line at the parent's indent, so that
clause's body executes on the then-path too. It is reachable whenever a
statement-carrying clause lands in the else slot — in practice after a
§8.1 `branchflip` arm swap. A debug-build assertion in
`printc/ (PrintC::emit_block_if)` requires every registered brace to be
resolved by its own frame, either fired or self-cancelled; the shape is pinned
end-to-end by `tests/stages/ghdec-branchflip-armswap.toml`.

**The declined-structure shell.** If the structured tree is *absent* (S8
produced no `sblocks`), the printer does not emit a flat op listing: it keeps
the brace-matched prototype shell and plants a single comment in the body
(`printc/ (PrintC::emit_function_document)`). The failure mode is
deliberately loud and syntactically valid, so batch consumers (`unlace
decompile-all --json`) get a parseable function with an explicit tombstone
rather than pseudo-C garbage. The comment distinguishes the two ways a
function can arrive here, because they call for different investigations: when
the drive recorded *why* the pipeline aborted for this function
(`crates/unlace-middle/src/substrate/funcdata.rs
(Funcdata::set_unlace_pipeline_failure)` — chapter [00](00-overview.md) §0.2), the tombstone is
`/* WARNING: decompilation failed: <reason> */`, naming the recoverable error
verbatim; otherwise the pipeline genuinely ran and structuring produced
nothing, and the tombstone is `/* WARNING: structured blocks unavailable
(structuring declined) */`. The reason text is flattened to one line and any
`*/` neutralized, so it can never break out of the comment.

**Expressions: the push/pop opcode walk.** A statement is one op tree:
`printc/ (PrintC::emit_statement)` opens a statement group, and `printc/
(PrintC::emit_expression_ir)` pushes an assignment token plus the output's
symbol if the root op has one, then recurses via the per-opcode push dispatch
`printc/ (PrintC::op_push_ir)` (the `PrintC::op*` overrides; the
opcode→token mapping is the data table `printc/ (op_emit_kind)`). Each
operand is fetched by `printc/ (PrintC::push_vn_ir)` with the simple rule of
the whole emitter: an **implied** Varnode expands in place — its defining op
is pushed recursively (threading the reading op down so the ZEXT/SEXT arms can
ask §9.1's is-the-extension-implied question); an **explicit** Varnode becomes
a leaf token (`printc/ (PrintC::push_vn_explicit_ir)`) — a constant
(dispatched by read-facing metatype to the float, enum-flag decomposition,
character, string-pointer (§9.4), or integer formatter, the last honoring
per-symbol display formats, the `U`/`L`/`LL` suffix flags from §9.1, and
signedness from the type), or a named variable, including the partial-cover
walk that renders `name.field`, `name[index]`, a `(int4)name` truncation cast,
or the artificial `name._8_4_` member when a Varnode covers only part of its
mapped symbol (`printc/ (PrintC::push_partial_symbol_ir)`).

A single-field struct covering the whole access consults the operation's
cached type resolution before descending into that field. A resolution to the
whole struct stops the walk; a field resolution still emits the member. This
keeps aggregate copies and returns whole and prevents an implied field access
from being appended twice (for example, `x.a.d.d` instead of `x.a.d`).
The walk also stops when it reaches the value's type at the current operation;
a nested single-field container must not be resolved a second time through a
cache lookup for a type that is not the value on that edge. Off keeps the
upstream walk, which descends into every single-field struct.

(unlace) The character formatter prints a byte above 0x7f of a `signed char` or
`unsigned char` type (a character type that is not the target's own `char`,
chapter 01's DWARF reader makes them) as a number of the type's sign, not as
`'\xc8'`: that literal is -56 or 200 by the sign of the compiling target's
`char`, so `c == '\xc8'` with `unsigned char c` is never true on x86. So does a
plain `char` constant that a comparison sets against such a value printed
without a cast (`compared_byte_sign`): C promotes that value by its own sign,
and the constant prints as `-0x38` or `200` to match. Otherwise plain `char`
keeps upstream's escape, which is that type's value. An extension
whose input is a one-element array read whole (`unsigned char b[1]` loaded as
one byte) asks the cast question of the element, so it prints `(int)b[0]`
where it printed the functional `ZEXT14(b[0])`
(`printc/ (sext_zext_facing_types)`).

**Which symbols enter the partial walk.** Upstream routes *every* partial cover
of a mapped Symbol through that walk — the walk itself decides, per type, what
token describes the access — and unlace does the same: STRUCT, UNION and ARRAY
symbols all enter it. The array case is the one worth stating, because an array
is the only composite whose member token can be chosen without looking at the
access size, and doing so is wrong. The walk's ARRAY arm applies upstream's
`TypeArray::getSubEntry` test — the access maps to element `off /
elementAlignSize` **only if** what remains of it after that division still fits
inside one element — so a one-byte read at offset 3 of a `char[16]` renders
`g[3]`, while an eight-byte read at offset 0 of the same symbol does not
describe any element and falls to the artificial member `g._0_8_`. That
distinction is not cosmetic: rendering the eight-byte access as `g[0]` names a
single `char`, so the emitted statement claims a width the program does not
use, and a reader (or a consumer diffing against a source build) cannot tell a
byte store from a word store. The rule is therefore that an array subscript is
emitted only where the subscript is the *whole* truth about the access, and the
sized `._<off>_<size>_` member carries every access that spans elements. The
same walk keeps descending afterwards, so an array of unions resolves past the
subscript into the cached field (`arr[3].ffield`).

**The whole-array cover** reaches the walk but not its ARRAY arm, because
upstream breaks out at the top of the walk whenever the request is the symbol
in full (offset 0, size equal to the symbol's) and leaves the caller to render
a bare name. For an array that break is the same size-blindness one level up:
unlace's caller then took its own whole-array `name[index]` branch, and a
sixteen-byte `movaps` transfer through a `char v30[16]` VM register bank
printed `v30[0] = v32[0];` — one byte named on each side of a sixteen-byte
copy — while the four-byte accesses to the same bank a few lines away printed
`v30._0_4_`. **(unlace) arraycoverwidth** (always on,
`crates/unlace-emit/src/p9_emit/arraycoverwidth.rs
(spans_multiple_elements)`) suppresses that break for a TYPE_ARRAY whose
element stride is smaller than the access, so a full-width cover falls to the
same artificial `._<off>_<size>_` member a partial one gets and the two
spellings agree: `v30._0_16_ = v32._0_16_;`. The predicate is deliberately
narrow — a scalar, a struct, a union, and any access that fits inside one
element are all left with the upstream break, so `g[3]` and the bare
whole-symbol name for a non-array are unchanged.

This is what makes the 16-byte register-pair return legible. P5's type factory
has no integer primitive wider than `max_basetype_size`, so a
`CONCAT88`-shaped return value is typed `undefined1[16]` (upstream behavior,
§5), and P6 merges the two halves the callee writes into that one local. The
halves are then eight-byte writes into a byte array — exactly the access the
subscript cannot describe — and they render `v1._0_8_` / `v1._8_8_`. The
whole-container operand reads `return v1._0_16_ << 0x40;` with the array-cover
width, which states the width but is still not compilable C: it
shifts a member of an array. What this does **not** fix is that container type
itself. Recovering it needs either a scalar wide-integer type or a mid-end fold
of the `CONCAT88(0,x) << 64` idiom; neither is done here.

For C output with `partialaccess` enabled on a 64-bit target, an inferred
sixteen-byte register temporary used only for bit extraction, copying, merging,
or bitwise operations, or combined as a number (a sum, a difference, a product, a
shift, a compare: `SEXT816(v2) != v1 * SEXT816(a0[v4])` after `__builtin_mul_overflow`),
is declared `unsigned __int128` instead of `char[16]`
(`crates/unlace-emit/src/p9_emit/widelocal.rs`). This keeps a
whole-width scalar load and its local assignment consistent. The rule requires
unmapped, unlocked, non-address-tied values whose type is an inferred array of
unknown bytes. A value loaded through a pointer, or copied out of another array
variable, keeps its array declaration: its right-hand side prints as an array
(`*(char (*)[16])p`), which C would convert to a pointer and assign to the
integer as an address instead of rejecting the statement. It does not retype
explicit arrays, parameters, globals, or addressable storage, and does not
change the IR or the volatile access count. GCC/Clang's wide-integer extension
is the same one used by the existing sixteen-byte pointer views. Other
wide-container cases retain their existing rendering.

A byte array that a vector intrinsic reads whole (`_mm_slli_epi16((__m128i)*v3, 8)` over a
`char (*v3)[16]`, or a global declared `char dat_41e0[16]`) has no C cast to a vector
(`cannot convert value to a vector`): the bytes are read through a pointer to the vector,
`*(__m128i_u *)&*v3` (`printc/casts.rs (array_as_vector)`). It applies to a load through a
pointer to the array and to a global's own name, which are objects with an address, and not
to an expression the printer spells as a number (`(__m128)CONCAT412(..)`), which C casts. When
a global is read at both a vector and the undefined-byte array of its size, the header declares
the vector, as the type recovery ranks it (`vectorvote`).

**Standard C for mapped byte arrays.** `bytearrayc` (default **off**,
`crates/unlace-emit/src/p9_emit/bytearrayc.rs`) provides a C11
rendering choice for direct integer accesses of two, four or eight bytes within
a mapped global array of one-byte integer elements. A one-byte access retains
its subscript; a whole one-element byte array explicitly uses element zero.
Partial and whole-array covers use the same checked interval:
the offset plus access size must fit within the mapped object. This does not
change the declared array type or the recovered operations.

Reads call an emitted `unlace_bytearray_load<bits>_<le|be>` helper through the
address of the first byte, then convert to the read-facing integer type. Stores
call the matching `unlace_bytearray_store<bits>_<le|be>` helper with the value
expression evaluated once. Same-width integer casts into an array view use
scalar bits instead of an invalid C array cast. The helper reads or writes exactly the requested
bytes through character pointers; it neither dereferences a wider pointer nor
requires alignment or an effective integer type for the mapped object. Explicit
unsigned shifts encode the target storage space's byte order, independently of
the host byte order. A read used in a store argument completes before the store
helper starts, preserving overlapping copies. Each width/endian pair has guarded
static inline definitions so independently emitted functions can share one C
translation unit. The preamble includes `<stdint.h>` and `<limits.h>` and asserts
that a C byte has eight bits. The `unlace_bytearray_` helper names and
`UNLACE_BYTEARRAY_C_` guards belong to this generated support surface.

The option deliberately leaves volatile accesses in their existing form:
splitting a wide device access into several volatile byte accesses changes the
observable access width and count, while casting a byte array to a wider volatile
pointer would invent alignment and aliasing guarantees. Their standard-C
representation requires an additional device/type contract. Read helpers accept
`const void *`, store helpers accept `void *`, and neither casts away a qualifier
on a source or destination argument. This option does not repair qualifier loss
in declaration recovery. Arrays nested in aggregates, stack/register containers,
noninteger values, non-byte-addressed spaces and other transfer widths also
retain their existing representation. Off retains all existing emitted C.
The authored CLI round trips in
`crates/unlace-cli/tests/mapped_array_c.rs` compile unchanged emitted
bodies at `-O0` and `-O2` with strict aliasing and UBSan, including unaligned
transfers, overlapping stores, signed reads, const sources, both ARM endian
variants and an unchanged named-struct control.

**Partial accesses as C (unlace `partialaccess`, default `on`).** Everywhere
else the walk ends on the artificial member, which is Ghidra's notation and not
C: `v1._4_2_ == 2`. `option partialaccess off` keeps that notation, and the
datatest scripts that pin it set the option off. With the option on, `printc/ (PrintC::push_partial_walk)` takes the
trailing `._<off>_<size>_` entry off the member stack and prints what it
describes (`printc/ (PrintC::push_piece_open)`, `partialaccess.rs
(Piece::plan)`). An access of a width C has a scalar for is the pointer access
it is: `((T *)&v1)[k]` when the offset is a multiple of the access width, with
`k` the offset divided by the width; `*(T *)&v1` at offset 0; `*(T *)((char
*)&v1 + off)` at an unaligned offset; `*(T *)&buf[off]`, and `*(T *)buf` at
offset 0, when the walk took the bytes out of a byte array (a `char[16]` local,
a synthesized record's `undefined1` filler), whose subscripts already count
bytes, as IDA prints `*(_DWORD *)&buf[8]`; and `((char *)&v1)[off]` when the
caller asked for the address of a position inside the symbol (the `sz == 0`
request of the spacebase arm, which wraps the result in `&`). The first form
is the spelling the cast pass already gives the same bytes reached through a
pointer (`((unsigned char *)a0)[7]`) and IDA's `BYTEn`/`WORDn` macros. `T` is
the type of the Varnode being printed when that type is exactly the access
width and is a scalar (an integer, boolean, float, pointer or unknown of 1, 2,
4 or 8 bytes, or a float of its own width); otherwise it is the unknown type of
the width, spelled by the active type speller -- except that an unknown-typed
access that carries a float (a float operation or a copy of a float wrote it,
or a float operation reads it) takes the float of its width, because an
integer `T` would make C convert the value where the binary moves its bits
(`*(double *)&v1[8] = a0 * a0;` for an AArch64 `d1:d0` pair). A 16-byte access
on a target with 8-byte pointers reads through `unsigned __int128`, the GCC
and Clang 16-byte integer (`return *(unsigned __int128 *)v1;`), which is local
to this rendering: the variable keeps the declaration it had.

A store into the low half of a variable that heritage wrote as a new value of
the whole variable, `v = PIECE(SUBPIECE(v_old, k), x)` with `v_old` and `v` one
variable, prints as that store (`printc/ (PrintC::emit_half_store)`,
`halfstore.rs (plan)`): `*(unsigned int *)&v12 = v3;` instead of
`v12 = CONCAT44(((unsigned int *)&v12)[1],v3);`, IDA's `LODWORD(v12) = v3;`.
The SUBPIECE must be implied, take exactly the bytes above `x`, and read a value
of the PIECE's width; `x` must be a scalar width and the space little-endian.

C has no scalar of 3, 5, 6, 7 or 9 to 15 bytes, and no form may compile to a
different meaning, so those widths are handled by what the statement does.
`printc/ (PrintC::emit_wide_copy)` prints a plain `COPY` into such bytes, or
into 16 bytes, as `memset` when the source is a constant whose bytes are all
equal and as `memcpy` when it is another such piece or a variable, with the
exact byte count (`memset(&v2,0,0x10);`, `memcpy((char *)&v1 + 0x10,(char
*)&d + 0x10,0x38);`); a whole array variable that takes a copy out of such
bytes is copied the same way, since an array cannot be assigned. A read of 3,
5, 6 or 7 bytes out of a scalar prints as the `SUB<in><out>(v,k)` intrinsic
the surrounding output already uses for a truncation, `k` counted from the
value's low end (the memory offset on a little-endian space, the bytes after
the access on a big-endian one). Any other read of such a width (bytes of an
array or a struct, `partialaccess.rs (Piece::load)`) on a little-endian space
prints as `*(T *)memcpy(&(T){0},&v,n)`, or with `(char *)&v + off` at a
non-zero offset: the `n` bytes copied into the low end of a zeroed `T`, the
smallest unsigned scalar that holds them (`unsigned int` for 3, `unsigned long
long` for 5 to 7, `unsigned __int128` for 9 to 15 on a 64-bit target). Any
other access of such a width -- a store of an intrinsic's value
(`v47._0_12_ = ZEXT412(1) << 0x40;`), a float value, a volatile access, a read
on a big-endian space, or a 9- to 16-byte access on a 32-bit target -- keeps
Ghidra's token, which no compiler accepts: an array-typed spelling would
compile, as an assignment error at best and as the address of the bytes at
worst. The member path stays inside the
address-of (`((unsigned int *)&v1.flagfield)[1]`, `*(unsigned long
*)&v11[0]`), every form is an lvalue so a partial store prints the same way,
and the offset is still the byte offset into the symbol's storage, so the
reading is the target's memory order whatever its endianness. The rendering is
C only (the Rust printer keeps its own spelling) and reinterprets the variable
through another type exactly as IDA's macros do, so recompiling it wants
`-fno-strict-aliasing`, as decompiled C generally does. The catalog default
stays off because the datatest corpus pins Ghidra's notation in two assertions
and applies no mode; the presets are what make the C spelling the default
rendering for a real binary. Over 36 stripped decbench binaries
(O0 and O2) under `--mode aggressive` the option replaces the 4,964 artificial
members of 805 functions: the 4,306 of a scalar width become pointer accesses;
of the 658 wider or odd ones, 211 read through `unsigned __int128`, the plain
stores and copies become 292 `memset` and 15 `memcpy` statements, 43 odd-width
reads become `SUB` intrinsics, and 89 keep the token, each a store of an
intrinsic's value. Nothing else changes.

C cannot assign an array, so a statement whose destination prints as a whole
array is a copy of its bytes in C output, whatever `partialaccess` says.
`printc/ (PrintC::local_array_copy)` handles a local declared as a byte array
(a vector register typed `char v[16]`): `__builtin_memmove` from the memory a
LOAD reads, `__builtin_memcpy` from another byte array, or a compound literal
of the operand's scalar type. `printc/ (PrintC::emit_array_store)` handles the
rest: a STORE through a pointer to an array of the stored width (`*a3 = x`
through a `char (*a3)[16]`, `*(char (*)[16])&a0[6] = x`), and an op writing a
global declared as such an array, of a width C has no scalar for (`char
dat_4154[16]` written by a 16-byte vector store; a float written into an
`unsigned char whole[4]` already prints as a float store). Both run after the
`partialaccess` and `bytearrayc` forms, which keep their own copies
(`memcpy(&v1,&v2,0x10);`). It prints `memcpy(dst,src,n)` with the exact width: the
destination is the pointer, or the array's name; the source is a local byte
array's name, the pointer a LOAD reads, or `&(T){value}`, where `T` is the
value's own type when C initializes it from the printed value (a scalar of
that width, a float, an Intel or ACLE vector) and otherwise the unsigned
integer of the width (`unsigned __int128` for 16 bytes on a 64-bit target, the
padded types above for odd widths). A call's result, or an intrinsic's whose
type is not a vector (an opaque `pshufb(...)`), declines and keeps the
assignment, since no integer type initializes from it.

**Leaves with no Symbol.** Not every leaf has one. When no mapped symbol covers
the storage the leaf falls through to the upstream `pushUnnamedLocation`
naming, `printc/ (unlace_unnamed_location_name)`: the register name covering
`(address, size)` if the translator has one, else the angr-style `dat_<addr>`
for a data space (§9.3), else the capitalized `Space<hex>` form —
`Stack00000008`, `Unique00001a80`. These name the *storage*, not a variable,
and are deliberately never declared: they are extern-like markers that a value
lives somewhere the analysis never resolved to a variable, exactly as upstream's
`stack0x00000008` is (unlace capitalizes the space and drops the `0x` so the
token is at least a legal C identifier).

**Globals wider than their Symbol.** `coreaction_render.rs (ActionMapGlobals)`
ports upstream `Funcdata::mapGlobals`. It groups the function's persistent
Varnodes that overlap in storage order. When a group starts inside a global
data Symbol but runs past its end, the function gets the header warning
`Globals starting with '_' overlap smaller symbols at the same address`, and
each interior Varnode of the group that no Symbol holds is named after the
Symbol and its byte distance from it (`small_4`, upstream `coverVarnodes`).
These names live on the function (`Funcdata::global_covers`). For a group no
Symbol holds, upstream creates a `DAT_` Symbol, typed by the widest Varnode when
it spans the group and `undefined<N>` otherwise. Unlace records the same group
(`Funcdata::new_globals`) and names that storage `dat_<addr>` when it prints it.

Upstream adds both kinds of Symbol to the global scope, so every function
decompiled after this one in the session sees them. Unlace's per-function
`GlobalQuery` is a snapshot no action can write, so with `option mapglobalsyms
on` (default off) the decompile driver adds them once the function is done
(`crates/unlace-emit/src/p9_emit/mapglobalsyms.rs (persist)`,
called from `decompile_step.rs`). The names are the ones already printed, and
storage some Symbol now holds is skipped. The next `build_arch_handle` snapshots
the new Symbols like any other. After `store64` writes an unnamed 8-byte global,
a `load_high` decompiled next reads its upper half as `dat_105000._4_4_` rather
than a separate `dat_105004` (`tests/stages/mapglobalsyms.toml`). The option
is off by default because it makes a function's output depend on which
functions were decompiled before it in the same session. A read that starts at a global data
Symbol but is wider than it prints the Symbol's name with a leading `_`
(`_small`, upstream `pushMismatchSymbol`) in every language but C; in C that
identifier is one no header declares, so the read is the Symbol's storage at
the read's width, `*(int8 *)&small` (`printc/symbols.rs`, both the bound and
the `naming.rs (global_overlap)` paths): gcc torture strlen-5's 8-byte reads of
a 6-byte string `s_7b50` printed `_s_7b50`. Such a read is no unnamed data to
`globalref` (`Direct::unnamed` is false where a data Symbol starts at the read),
and the printer records the Symbol among the named globals, so the header
declares `s_7b50` alone. One that starts inside the Symbol prints as unnamed
storage. Function Symbols take no part: an import slot named
after its function keeps its plain rendering
(`tests/stages/mapglobals.toml`).

One unnamed high-variable case is deliberately canonicalized before that
choice. If any member is the unaffected input stack pointer, every member uses
that member's storage-form leaf (`Register0000000000000000` on x86-64), with
the translator's register-name shortcut disabled. Copy propagation can merge
the input stack pointer with register and unique-space members; printing each
member's own address would otherwise make one value appear under unrelated,
undeclared names such as `RAX` and `Unique10000064`. This spelling change does
not synthesize the definition that may be absent after the merge.

The same leaf serves the **spacebase** arm of `printc/
(PrintC::op_ptrsub_ir)`. A `PTRSUB(sp, off)` is a reference into the stack (or
global) frame; P6 binds a Symbol to the offset constant whenever the recovered
frame layout has one, and the arm then renders `&local_10` / `&myval.b`
through the partial-symbol walk above. When P6 bound nothing — the frame's
spacebase could not be tracked to a constant, so every reference stays relative
to the *entry* stack pointer and the offsets land outside the mapped frame,
which is what an `alloca`/`_chkstk` stack probe does — the reference still
names real storage, and it renders `&Stack00000008` through the same
unnamed-location leaf (`printc/ (PrintC::push_spacebase_unnamed_ir)`, whose
address comes from `printc/ (spacebase_unnamed_address)`, the C++
`TypeSpacebase::getAddress`). What that arm must not do is fall back to the
*functional* render `PTRSUB(ESP, 8)`, unlace's behavior before this leaf existed:
`PTRSUB` is an internal p-code operator and `ESP` a raw machine register, and
emitting either makes the whole function something no C parser accepts
(`tests/stages/ghdec-spacebase-unnamed.toml`, DIV-46).

An unnamed **incoming address** has a narrower, reconstructible case. For
`x86:LE:64:default:gcc` with the ordinary SysV prototype model, an eight-byte,
byte-addressed descending stack based on `RSP`, and a resolved entry-stack
offset of at least eight, C renders the address as
`((char *)__builtin_dwarf_cfa() + (offset - 8))` (omitting a zero addition).
`callerstack.rs (address)` validates those facts. AMD64's canonical frame
address is entry `RSP + 8`; GCC's [CFA builtin lowering](https://github.com/gcc-mirror/gcc/blob/master/gcc/builtins.cc)
and [AMD64 incoming-frame offset](https://github.com/gcc-mirror/gcc/blob/master/gcc/config/i386/i386.h),
and Clang's [builtin lowering](https://github.com/llvm/llvm-project/blob/main/clang/lib/CodeGen/CGBuiltin.cpp)
provide this compiler extension. The expression names the original caller
area even when recompilation creates a different local frame. It introduces
neither a local object nor a parameter and preserves an explicit `void`
prototype. Functions using this expression receive `__attribute__((noinline))`
in both their definition and exported prototype: inlining would change which
call frame the builtin names. `printc/ (PrintC::caller_stack_function)` finds
these address uses; direct storage loads/stores do not acquire this attribute.
Named parameters and locals retain their symbol expressions. Return-address
offsets below eight, negative local offsets, other compiler specs, calling
models, architectures, and non-C output retain their existing handling; their
ABI is not inferred from AMD64. Native GCC and Clang O0/O2 checks in
`crates/unlace-cli/tests/caller_stack_cli.rs` compare actual entry
addresses and sixteen-byte pipe payloads from adjacent caller storage, using
both single-function and project output and direct same-translation-unit calls.
Typed integer and structure pointer returns retain the emitter's outer pointer
cast and rebuild without pointer-compatibility warnings.

The structure arm has the same failure through a different door. C++
`opPtrsub` reads the pointer type of the *variable* the base belongs to
(`getHighTypeReadFacing`), and the unlace printer reads the base Varnode's own
type, which is the same thing until one member of a merged variable carries a
narrower pointer than the rest. A global assigned a `struct_N *` and also read
back into a loop over `unsigned int *` is such a variable: `ActionSetCasts`
inserted `PTRSUB(dat_263f0, #0)` against the variable's `struct_N *`, and the
member feeding it reads `unsigned int *`, whose pointee is no structure, so the
op fell to the functional render and printed `v4 = PTRSUB(dat_263f0,0);`.
`printc/ (ptrsub_resolves)` asks whether the member's own type can name a
member at all (a pointer to a structure, union, array or spacebase, or a
relative pointer), and only when it cannot does the arm take the variable's
type instead (`printc/ (high_pointer_type)`: a mapped symbol's type, else
the merged variable's type representative), which prints
`v4 = &dat_263f0->field_0x0;`. Every output this changes was the functional
render before; on `main` one `tar` O0 function printed it
(`a0->field_0x8 = PTRSUB(dat_9f6a8,0);`).

With `stackviews`, a structure or union member's operation-facing pointer type
can differ from its base variable's C declaration. A detached address snapshot
may be an integer, or a temporary may hold both a node address and the address
of a pointer slot. `crates/unlace-emit/src/p9_emit/memberbase.rs
(needs_cast)` compares that declaration with the pointer used to select the
field. Differing same-width integer or pointer representations receive an
explicit pointer cast before `->`. The member offset follows the selected
pointee; snapshot declarations and byte arithmetic keep their existing
representations. Matching types, implied expressions, relative pointers and
explicit `nocasts` retain their ordinary rendering.

A bitfield read or written through a LOAD or STORE chooses member (`.`) or
pointer (`->`) syntax in `printc/ (check_bit_field_member)`. As upstream
does, a bitfield at a nonzero byte offset skips the PTRSUB that reaches its
storage before looking for a member access underneath. A PTRSUB whose offset
falls strictly inside the bitfield's container is skipped as well: it reaches
part of a container that starts at offset zero, as the C parser lays out a run
of bitfields, so a two-byte load of `wide` at offset 1 prints `p->wide` rather
than `p.wide`.

**Precedence without an AST.** Operators and leaves are not buffered into a
tree; they stream through a reverse-polish stack. `printc/ (PrintC::push_op)`
pushes an operator's static token — the singleton table `printc/ (tokens)`
carries each C operator's precedence, associativity, arity stage, spacing, and
its negated complement — and *at push time* decides parenthesization by the
pure predicate `printlanguage.rs (parentheses)`: compare the enclosing token's
precedence/associativity/type against the incoming one, with special stages
for pre/post-surround tokens (calls, subscripts, casts) and the (unlace, DIV-1,
GH-2786) rule that adjacent identical `-`/`+` prefix tokens always
parenthesize so they cannot merge into `--`/`++`.

Two of those tokens are not the ones integer arithmetic uses. `*` and `+` are
associative over the integers, so an operand built by the same token needs no
parentheses on either side and a chain of them flattens to `a * b * c`. IEEE-754
arithmetic is not associative: `a * (b * c)` rounds at different points than
`(a * b) * c` and can differ in the last bit, so flattening a float chain emits C
that computes a different value than the p-code it came from. `CPUI_FLOAT_MULT`
and `CPUI_FLOAT_ADD` therefore push their own tokens, `printc/
(tokens::FLOAT_MULTIPLY)` and `printc/ (tokens::FLOAT_PLUS)`, spelled and
ranked exactly like the integer pair but carrying `left_to_right_only` instead of
`associative`. That flag is the third answer `printlanguage.rs (parentheses)` can
give a same-token operand: `associative` leaves both operands bare, a plain
non-associative token (`-`, `/`) parenthesizes both, and `left_to_right_only`
leaves the first bare and parenthesizes the second. It is the exact rule, because
C already groups `*` and `+` left-to-right: a left operand re-parses into the
tree it came from, and only a right operand needs the parentheses to survive the
round trip. So the two orderings a compiler can emit stay distinguishable in the
output -- `a * b * c` for the left-grouped one and `a * (b * c)` for the
right-grouped one -- where before they printed identically
(`tests/stages/floatgrouping.toml`). Float subtraction and division already
reached the right answer through the non-associative integer tokens they share.

`printc/ (PrintC::push_atom)` emits a leaf and then unwinds every operator whose
operand count is now satisfied (`emit_op` prints each operator's text at the
right visit stage — between operands for binary tokens, at open/close for
surrounds). Contextual rendering flows through a modifier word saved and
restored around each descent (`printlanguage.rs (PrintContext)`): e.g. a LOAD
feeding a STORE address prints `*ptr` or hides the dereference
(`print_load_value`/`print_store_value`), a negated condition flips a
comparison token to its complement instead of printing `!`.

**The pretty-printer.** All of the above emits *logical* tokens. By default
unlace prints them straight to the plain emitter, one statement per line,
where upstream always breaks lines at 100 columns. `option maxlinewidth N`
(20 to 10000) selects upstream's line breaking for plain text:
`printc/ (PrintC::set_max_line_size)` puts `EmitPrettyPrint` in front of the
plain emitter, and `printc/ (PrintC::set_markup)` keeps it when it restores
plain text after a markup render. The markup back-end is never wrapped, and
only C output is: Go ends a statement at a line break, and Rust and Go print
unbroken (`printc/ (PrintC::set_name)` re-selects the emitter when the
language changes). Only the console's `print C` (and so plain `unlace decompile` text) is
broken: the batch render behind `--json`, `decompile-all` and the browser front-end
returns records that address its code line by line (warning lines, line
mappings, the call-argument positions later casts are written at), so
`crates/unlace-console/src/project.rs (decompile_pulled)` prints each
of its functions unbroken (`printc/ (PrintC::suspend_line_size)`). A label
line fires a pending `else` brace before the label, as it does without the
pretty-printer (`prettyprint.rs (EmitPrettyPrint::try_tag_line_indent)`). The
line size also bounds `option commentindent`: an indent of N or more is refused
(`printc/ (PrintC::set_line_comment_indent)`), as upstream does
(`tests/stages/maxlinewidth.toml`). The datatest corpus passes unchanged
with `maxlinewidth` set to 100 or 200. When selected, line breaks
are chosen by `prettyprint.rs (EmitPrettyPrint)`, an Oppen-style streaming
formatter transcribed verbatim because its breaks are part of the byte-exact
output: tokens queue in a circular buffer (initial capacity 300, grown by 200
with reference fixup) while a scan pass computes each open group's size — held
negative until the group's close commits it — and `advanceleft` flushes tokens
whose size is final. A forced newline carries the `999999` "won't fit"
sentinel as its space cost so it always breaks; an ordinary break token whose
content no longer fits either indents to the group's saved column or, when
breaking would recover fewer than 10 characters, stays on the line;
overflow permanently raises inner indents to guarantee at least half a line of
working space (`prettyprint.rs (EmitPrettyPrint::overflow)`), and inside a
comment every forced break re-emits the comment fill prefix. Defaults: no
line limit (`option maxlinewidth`), indent step 2 (`option indentincrement`),
comment indent 20; brace placement per construct via the four `braceformat`
fields of `printc/ (PrintCOptions)`: if/loop/switch braces sit on the same
line as their construct, and a function's brace sits directly under its
prototype (unlace DIV-34 — upstream's `skip_line` default leaves a blank line
between the prototype and `{`; `option braceformat function skip` restores
it, exercised by `tests/stages/cnorm-protogap.toml`).

**Position maps.** Every token can carry a resolved back-reference,
`prettyprint.rs (MarkupRef)`: an op reference (the op's `getTime`, the same id
the function's `<ast>` encoding writes as `<seqnum uniq>`) and a Varnode
reference (`getCreateIndex`, the `<addr ref>` id). On the plain-text path no
reference is even computed — output is byte-identical to a markup-less build —
but under `EmitMarkup` (selected by `printc/ (PrintC::set_markup)`, the
ghidra-mode front-end) `<variable>` elements carry `varref`/`opref` (declarations add `symref`) and `<op>` elements carry `opref`; plain `<syntax>` elements carry only color/content that resolve against the AST by
construction, which is how the Ghidra client maps a clicked token back to
p-code, and how statement groups map to addresses.

**Token source map** (unlace). A front-end that links the C to the machine code
needs every token of the *plain* text with its place in it, and the plain
emitter keeps no references. `EmitMarkup` therefore optionally records each
token as it encodes it (`crates/unlace-emit/src/p9_emit/prettyprint.rs
(EmitToken)`): its line, its column in UTF-16 code units, its kind (syntax,
variable, value, op, funcname, type, field, comment, label), its colour and
the `opref`/`varref` it carries. The column model is `EmitNoMarkup`'s,
replayed: a line break fires any pending brace first and then moves to the
current indent (or to the explicit indent of `tag_line_indent`), and every
emitted text advances the column by its length, so a token lands exactly where
the plain back-end printed the same characters; blank tokens are dropped and
surrounding spaces trimmed. A `tag_type` records one token for the whole
declarator front (`unsigned long *`) and mutes the per-word split the packed
encoding makes for the Ghidra client. Anything printed in the constant colour
(a `tag_variable` literal or a plain `print`) and case labels are `value`
tokens. Declaration context rides along: tokens inside the return type, the
prototype, and a local declaration are marked, and a comment or label keeps the
space and offset it is attached to. `printc/ (PrintC::doc_function_tokens)` runs the same
`emit_function_document` sequence with capture on. `option indentincrement`
lives on the emitter leaf, so `printc/ (PrintC::set_markup)` carries it into
the leaf it swaps in: without that, the markup leaf would indent by the default
2 (shifting every column) and the plain printer restored after it would print
every later function of the batch at 2 as well.
`crates/unlace-decomp/src/infra/decompile_drive.rs
(print_c_with_srcmap)` renders the plain text first and the captured markup
second — the text is byte-identical to `print_c_with_provenance` — and the
MSVC cookie-return presentation rewrite reports each line pair it edits so the
tokens follow it (`srcmap.rs (apply_cookie_rewrites)`: the blanked
assignment loses its tokens and the return line becomes `return`, the literal
carried from the assignment, `;`).
`crates/unlace-emit/src/p9_emit/srcmap.rs (resolve)` then
places the tokens in the trimmed `code` (lines shift by the number of leading
breaks the trim removed), resolves `opref` to the instruction address (a
comment's or label's own address only when it lies in the function's code
space — a `// stack - 0x10` note names a frame slot, not an instruction), a
call's function name to its callee's entry, and a variable token to its row in
the reported variables (by the varrefs that row's line evidence came from, else
by a unique name, among the parameters for a token in the prototype), and names
the declaration a token sits in (`local`, `param`, `return`, `function`). The
line mappings of both provenance renders are numbered the same way — against
the trimmed text — which matters for Rust output, whose attribute line makes
the render open with two breaks rather than one. `srcmap.rs (verify)` is the contract: the tokens are
in order and inside their lines, each slice of the code equals its text, and
every code unit between them is a space — so joining a line's tokens with the
gaps as spaces rebuilds that line exactly. A caller ships the tokens only when
the check passes and otherwise reports an empty list with the reason, never a
drifted map. The RPN stack carries each op and Varnode reference as the arena
key's whole 64-bit form (`crates/unlace-emit/src/p9_emit/printlanguage.rs
(IrKey)`), and the comment sorter's op cursor likewise: on a 32-bit target — the
browser build — a `usize` would drop the key's version half and every reference
resolved from it would dangle.

**The token map on the command line** (unlace). `unlace decompile --json --tokens`
and `unlace decompile-all --json --tokens` add `tokens` and `tokens_error` to
every record. They are the browser study view's records: the flag sets
`DecompileOptions::want_tokens`, the one request both front ends make, and
`crates/unlace-cli/src/decompile_all/tokenmap.rs (fields)` writes what
`crates/unlace-console/src/inspect.rs (FuncDetail::resolve)` returned, with a
token's `global` address from `crates/unlace-console/src/project.rs
(FuncResult::token_global)`, which the wasm serializer calls too. The flag is
opt-in: without it no capture runs and the document is byte for byte what it
was; with it a whole-binary run executes 1.1-2.4% more instructions (four
x86-64 fixtures of 13 to 400 functions, user mode, one pinned core) and its
document is 3.5 to 7.4 times as long. A `--jobs` worker's
record has no place for the map, so `--tokens` with more than one job is an
argument error.

A whole-binary C run edits `code` once more after the render: where a callee
declares a character pointer and a call passes a scalar address,
`project.rs (reconcile_pointer_arguments)` inserts a cast at the argument. The
map follows the edit:
`srcmap.rs (insert_casts)` adds a `(`, a `type` token and a `)` at each cast
that was applied, the kinds the printer gives a cast of its own, and moves the
later tokens of that line right by the cast's length;
`inspect.rs (FuncDetail::insert_casts)` keeps the per-token global references
aligned and runs `verify` against the edited text, so the map still ships only
when it rebuilds `code` exactly. Over the 1,399 ELF, PE and Mach-O fixtures of
the repository that load without `--target`, decompiled whole through the CLI,
all 47,205 function bodies verify (16.0 million tokens), and `code` is
identical with and without the flag;
`crates/unlace-cli/tests/tokens_cli.rs` holds the same checks as the
console-path test over seven of them in C and Rust.

`unlace map` (`crates/unlace-cli/src/map.rs`) asks the map two questions about
one function, which it decompiles as `unlace decompile --json --tokens
--storage` does. A span of the text maps to the set of `address` values of the
tokens it touches: a token on `line` covers the half-open column range
`[col, col + len)`, places are ordered by line and then column, and a token
is touched when it starts before the span's end and ends after its start, so
`--line N` is the span from `N:0` to `(N + 1):0`. An instruction address maps
back to the runs of text that came from it: tokens with that `address` that
follow one another on one line form one run, from the first one's start to the
last one's end. The same answer lists the variables live at the address: every
variable with a `storage` piece (`docs/spec/06-variables-and-merge.md`,
"Variable storage") one of whose ranges holds it, with those pieces; the two
rows a parameter and its spill slot have under one name answer as one variable.
The `unlace` crate's `unstable::mapping` module
(`crates/unlace/src/unstable/mapping.rs`) offers the same three queries as typed
calls, through `crates/unlace-cli/src/embed/mapping.rs` and so through the same
functions.

**Literal format.** The remaining P9/`literal-format` knobs all act at the
constant/type-name chokepoints of this walk: `option integerformat`
(hex/dec/best — "best" scores which base makes the constant's digit pattern
most natural, `printlanguage.rs (most_natural_base)`), `option nullprinting`
(the `NULL` token for pointer zeros — unlace DIV-35 flips it default-ON, so a
null pointer renders `NULL` where upstream renders `(type *)0x0`; `option
nullprinting off` restores the casted form, exercised by
`tests/stages/cnorm-nullprint.toml`), `option inplaceops` (unlace DIV-36
default-ON with the `emitInplaceOp` consumer ported: a standalone statement
`out = out OP y` whose first input is the same HighVariable as the output
renders as the compound assignment `out OP= y` for the ten integer
operators, and a negative signed INT_ADD addend folds to `out -= c`;
when the variable covers only part of its mapped symbol (a 4-byte field of
an 8-byte global), its read form is a cast (`(int)origin`) and not an
lvalue, so the left side renders from the statement's output in the store
form a plain assignment uses (`*(int *)&origin += 1`,
`printc/ (inplace_target)`); comma contexts — for-loop headers and condition-block side effects — keep
the spelled-out upstream form, so `for (...; i = i + 1)` is unchanged;
`option inplaceops off` restores everything, exercised by
`tests/stages/cnorm-compoundassign.toml`), and
the (unlace, DIV-6) `realtypes` relabel: residual `TYPE_UNKNOWN` values render
as size-correct real C types (`char`/`unsigned short`/`unsigned
int`/`unsigned long`) at the declarator/cast chokepoints, without touching
the actual data-type lattice — `option realtypes off` restores
`undefined<N>`. The **same** size table applies to a `TYPE_UNKNOWN`
*pointee*, so `undefined8 *` reads `unsigned long *` and `undefined4 *`
reads `unsigned int *`: the relabel is presentation only, and the index and
cast expressions the walk builds elsewhere are still scaled by the original
pointee size, so a declaration that shrank its pointee would contradict its
own body (`void *a3` alongside `a3[1]` meaning byte offset 8 — not
compilable C, and a store cast down to `*(void *)` loses its width
entirely). `void` is therefore only the **fallback** under a pointer, for
the residual sizes with no natural single C type (0, 3, 5, 6, 7, …); as a
scalar those sizes keep `undefined<N>` (DIV-48,
`printc/ (realtype_unknown_base)`, exercised by
`tests/stages/ghdec-realtypes-pointee.toml`). A genuine `TYPE_VOID` pointee
is not a residual unknown and never enters the relabel, so the opaque
`void *` of `free`/`malloc`/`memcpy` is unaffected. Per-symbol format assertions
(`map convert`, `force varnode`, `force constant`, `force datatype`) override
the global format at the same point ([docs/options.md](../options.md)). `force
constant <addr> <format> [<value>]`, which the `--assert format` directive
lowers to, names the constant by the address of the instruction that reads it
instead of by a dataflow hash or a p-code sequence number (chapter 00, the
assertion plane).

Signed integer constants are normalized to their declared byte width before
choosing their sign, magnitude, and numeric base
(`crates/unlace-emit/src/p9_emit/printc/ (resolve_integer_format)`).
A four-byte `0xfffffffffffffffc` carrier therefore prints as `-4`, just like
`0xfffffffc`; upper carrier bits also cannot turn a positive narrow value
negative. Forced numeric radices retain this width interpretation. Character
overrides, unsigned rendering, and unsized constant handling retain their
existing paths.

Anonymous function types with a stored prototype participate in the C declarator
walk alongside pointers and arrays. The function contributes a parameter suffix,
then the walk continues through its return type. Parameters use recursive abstract
declarators, an empty fixed parameter list spells `(void)`, and a variadic list
retains `...`. Prototype model and ABI recovery are unchanged.
Unknown return bases use only pointer modifiers inside their return type when
deciding the `realtypes` fallback, preserving a scalar return's recorded width.
This applies to locals, parameters, fields, globals, casts and exported type
strings; a known `unsigned int (*)(void)` must not fall back to `undefined1 *`.
Named typedefs and code types without a stored prototype retain their existing
spelling. This only prints the recorded type; it does not infer a callback
signature or change indirect-call ABI recovery.

**Valid C type names** (unlace, DIV-75, `option ctypes`). `realtypes` covers only
residual `TYPE_UNKNOWN`, and the *named* core types beside it are not C at all:
unlace interns them as `uint1`/`int4`/`float8`/`float10`/`code`, a verbatim port of
upstream's no-`<coretypes>` fallback branch, which the real Ghidra application
never takes because its Java side supplies its own names over the wire. That
split is directly observable — one function declares `unsigned int v3;` (relabelled)
next to `int4 v1;` (not) — and it is why the emitted C does not compile.
`crates/unlace-emit/src/p9_emit/ctypes.rs (core_type_spelling)`
extends the same one chokepoint to every core type: the type's *size* is matched
against the target's own declared widths, in declaration order, first hit wins
(the port of Ghidra's `DataOrganizationImpl.getIntegerCTypeApproximation`).
Declaration order is what makes it per-architecture rather than a guess: under
LP64 both `long` and `long long` are 8 bytes and an 8-byte integer must read
`long`, while under ILP32 and LLP64 `long` is 4 and the same size lands on
`long long`. The widths come from the compiler spec (chapter
[05](05-types.md) §5.1); the same size therefore renders `unsigned long` on
x86-64 System V and `unsigned long long` on i386, from one table.

Three cases resist an exact answer, and each is decided rather than left to fall
out of the table. A 1-byte integer is `signed char`/`unsigned char`, never bare
`char` — its signedness is implementation-defined, and unlace reserves the `char`
core type for text. That `char` core type is itself signed, so where the target's
plain `char` is unsigned it cannot be spelled `char` either: on AArch64 under the
`default` compiler spec (AAPCS64; not Apple, whose ABI keeps `char` signed, nor
`windows`), `ctypes.rs (plain_char_signed)` marks the model unsigned and a
`char`-typed scalar, cast or array element prints `signed char`, so the emitted C
sign-extends when it is compiled for the target (`tests/stages/aarch64-signed-char.toml`).
A `char` reached through a pointer keeps `char`: that is how text is declared. `code` is Ghidra's pseudo-type for a function body and only
ever reaches the output as `code *`, which becomes `void *`. And floating point
is the one place an approximation is unavoidable: an exact width match wins, but
a width above `double` with no exact match spells `long double`, which is how the
x87 `float10` is reached. No target has a 10-byte `sizeof` — the x86 cspecs
record 10 as the *value* width and annotate the storage in a comment — so that
spelling is an approximation of storage, deliberately the same one the recompile
prelude already makes, since the emitted `.c` and `.h` must not disagree. Below
`float`, the 2-byte binary16 `float2` spells `_Float16` (ISO TS 18661-3, C23;
GCC and Clang); the recompile prelude does not typedef `float2`, since compilers
without `_Float16` would reject the whole prelude.

Integer widths with no C type at all (3, 5, 6, 7, and 16-byte integers) keep
their `undefined<N>` form. They are **not** widened: `(undefined3)x` is a 24-bit
truncation and `(unsigned int)x` is not, so rounding up would change what the
emitted code means.

The rename is presentation only — the interned core types keep their names,
because a core type's id is `hash_name(name)`, Ghidra-style identifiers are
derived from the first character of the type's name (`float8` is what makes
`fVar1`), and the console's C-type parser resolves base types solely through
`TypeFactory::find_by_name`, which the corpus feeds `int4`/`float8` from 269
script lines. The shipped catalog default is `off`, which is what the XML
parity corpora and an explicit `--mode reliable` run at (42 datatest assertions
pin the Ghidra spellings). The `aggressive` and `fast` presets turn it on, and
`auto` turns it on at every input size, the `reliable` tier from 500 KiB to
2 MiB included (chapter [00](00-overview.md), *Modes*). Valid C is therefore
the rendering every real-binary surface gets, whatever the input size. Before
that, a binary of 500 KiB or more fell back to the interned names, and an
8-byte element cast such as `((int8 *)a0)[4]` read like a byte offset of 4 at
an element offset of 0x20 (GH-1063). Exercised by
`tests/stages/ctypes.toml` and the per-architecture CLI gate
`ctypes_per_arch`, which also runs `--mode fast` and `auto` at each size tier.

## 9.3 Naming

**(angr) namestyle — the policy.** The master toggle `option namestyle
angr|ghidra` (default `angr` since DIV-5; live flag `name_style_angr` set in
`crates/unlace-middle/src/infra/architecture.rs
(reset_defaults_internal)`) re-skins every *default* (generated) name; user
and recovered names are never touched. The policy helpers live in
`crates/unlace-bandb-base/src/p6_variables/naming.rs` with the pure
address renderers in `crates/unlace-middle/src/p0_knowledge/database.rs
(unlace_global_data_name, unlace_function_name, unlace_label_name, unlace_arg_name)`.
Under the angr scheme: locals and decompiler temporaries are `v1`, `v2`, … —
**sequential per function**, not SSA-subscripted (one name per merged
HighVariable, exactly one counter); parameters with no recovered name are
`a0`, `a1`, … by signature slot; global data reads `dat_<addr>` (lowercase
bare hex), unnamed callees `sub_<addr>`, goto targets `label_<addr>`
(`printc/ (PrintC::block_label_name)`, from the target block's entry
address so goto and label always agree). Two printed labels can start at
the same address: `ActionReturnSplit` clones a shared return block once per
goto edge, each clone keeping the original's address cover, and a clone
spliced into its predecessor still starts at the return block's address.
When two such copies are both goto targets, each would print
`label_<addr>:`, a duplicate label (a C compile error) that leaves every
goto to either copy ambiguous. Before the body prints,
`crates/unlace-emit/src/p9_emit/printc/ (PrintC::assign_label_names)`
walks the structured tree in child order over the leaves that print a
label; the first leaf with a given name keeps it and the n-th takes
`label_<addr>_<n>` (`LAB_%08x_<n>` in ghidra mode). A goto resolves its
target's front leaf through the same table, so it names the copy it jumps
to. A function with no shared label prints exactly as before. Under `ghidra` the upstream scheme
returns: `param_N`, type-prefixed `iVar1`/`uVar2`-style locals
(`crates/unlace-bandb/src/p6_variables/coreaction_cleanup.rs
(unlace_default_local_name)`), `func_`/`code_` addresses. Both schemes are
recognized as "generated" by `naming.rs (unlace_is_generated_name)` so
cross-function name recommendation never propagates a default name.

A data read through an import slot is the exception to `dat_<addr>` (`importdata`,
`naming-policy`). The option is on by default; `option importdata off` keeps the
slot dereference `*dat_<slot>`. A data import — a Mach-O `__got`/`__auth_got`
entry, a dyld-cache coalesced GOT slot, a PE IAT entry — is reached through a slot
the dynamic loader fills with the import's address (`ldr x8,[slot]; ldr w8,[x8]`).
The loader already names that slot for the import and paints it `externref`, which
is how `ActionDeindirect` turns a *call* through it into a direct call to the
import. A *data* read is not a call, so it printed as a dereference of the
anonymous slot, `*dat_<slot>`. With the option on, `PrintC::op_load_ir`
(`crates/unlace-emit/src/p9_emit/printc/ (import_slot_name)`) renders
a LOAD whose pointer is such a slot as the import itself — `*slot` where the slot
holds `&imported_counter` is `imported_counter` — resolving it exactly as
`ActionDeindirect` resolves a call through the same slot (`query_function` on the
externref persist address, after a plain COPY chain). Calls never reach this path,
since deindirection consumes them first, and a read through anything that is not an
externref import slot prints as it did without the option. It depends on the slot
being painted: PE Import-Directory slots and the typed Mach-O lazy/non-lazy
symbol-pointer slots by `peimportcall`, ELF `GLOB_DAT` GOT slots by `elfgotimports`
(chapter [01](01-program-prep.md)), which is committed under this same gate, so it
is a no-op when neither paints. A pointer that reaches the LOAD through a phi rather
than a COPY chain is left as the dereference. A slot pointer the body
holds in a named local (`v2 = stdout_ptr;`, then several reads through `v2`) names
the import only while some other printed statement still reads that local: when
every read of it is such a load, the loads keep `*v2`, so naming the import never
leaves the local's assignment dead.

The slot's own value, used without a dereference, is the import's address: Swift
passes a witness table, type metadata or a conformance descriptor to the runtime
this way (`swift_getWitnessTable(conformance, type, args)`), and Objective-C a class
object as a message receiver. With the option on, `PrintC::push_vn_explicit`
(`crates/unlace-emit/src/p9_emit/printc/ (import_slot_address)`)
renders a read of a Mach-O import slot whose import is a data object (the slots
`machodataslots` classifies from the import's mangling, chapter
[01](01-program-prep.md)) as `&<import>` instead of `dat_<slot>`, named by the same
`query_function` lookup. An ELF `GLOB_DAT` slot of an undefined symbol is such a
slot too (`elfgotimports` marks it): clang hoists `&stderr` out of a loop as one
read of the slot, which printed `v6 = stderr_ptr;`, a name no object carries, and
prints `v6 = &stderr;`. A Mach-O function import's slot keeps its name, so a test of
a weak function's address still reads the slot. On a Windows PE (the loader's
`image_windows_user` fact) a function import's IAT slot is read the same way as a data
import's: MSVC caches an import's address in a register or frame slot before a loop
(`mov eax,[__imp_GetTickCount]; mov [ebp-4],eax; ... call [ebp-4]`), and the read
renders `&GetTickCount` instead of `dat_<slot>`; a PE import is never weak, and a
call through the slot is deindirected before it reaches the printer. It does so only for the value the loader
put there: a read whose varnode is a function input, or comes from one through call
side effects (`INDIRECT`) and joins (`MULTIEQUAL`); a value the function stored into
the slot keeps the slot name. So do a read narrower than the slot and a read by an
operator C does not apply to a pointer (a mask, a shift, a multiply or a division:
`dat_<slot> | 1`, never `&<import> | 1`); an addition stays `&<import> + 8`.

The import is another image's object, which no header declares, so a
`decompile-project` export that names it did not compile (`'stderr' undeclared`).
Each body records the data imports it names this way with the type it gives
each: the type of the LOAD a read through the slot yields, or the pointee of the
pointer `&<import>` is. `callprototypes::declarations` adds `T name;` for an
import with exactly one such type to the body's call declarations, which the
header declares beside the call targets: `extern FILE *stderr;`. An import read
at two types, or at none (an `undefined` read, a code type), gets no declaration.

(unlace `neonintrin`, default on) AArch64 Advanced SIMD prints as the ACLE intrinsics of
`<arm_neon.h>` on the ACLE vector types (`crates/unlace-middle/src/substrate/neonintrin.rs`).
The AArch64 SLEIGH spec lifts most NEON instructions to `NEON_<mnemonic>` user ops whose
last input is the element size in bytes, plus `a64_TBL(tbx, tables..., index)`.
`op_callother_ir` renames such an op before the `acleintrinsics` names are tried:

- **Name:** the mnemonic table gives the ACLE stem and the element type (`smax` is
  `vmax` signed, `fmax` is `vmax` float), and the element-size immediate gives the width.
  The `q` comes from the size of the first vector input, and the immediate is not printed.
- **Narrowing and widening:** these forms (`sqxtun`, `rshrn`, `raddhn`, `umull`,
  `uaddlv`) are named by their source type. Their `2` forms are the `_high` intrinsics.
  A narrowing op's first input is its destination, which only the `2` form reads.
- **Table lookup:** `a64_TBL` is `vqtbl<n>[q]_u8` when its first input is zero (a constant
  or its zero-extension), `vqtbx<n>[q]_u8` otherwise.
- **Fixed names:** the crypto ops keep fixed names (`vaeseq_u8`, `vsha256hq_u32`). The
  single-operand `aesmc`/`aesimc` drop the destination input.
- **Scalar forms:** a user op with no element-size immediate keeps its SLEIGH name.

Each op's vector operands and result get the type its element type and size name
(`int32x4_t`, `uint8x16_t`): `vector_userops` holds a kind code per op, and a code whose
lane nibble is `0xf` reads the lane width from the call's immediate. At the top of
`op_push_ir_inner`, a `SUBPIECE` of a value with such a type that reads exactly one lane
prints as `vget[q]_lane_<t>(v, n)`. At `all`, the flow walk also runs `fuse_neon`
(`lanefuse.rs`):

- a lane-wise run of ADD/SUB/MULT or FLOAT_ADD/SUB/MULT/DIV over 8- or 16-byte registers
  becomes one built-in (`vaddq_s32`; integer lanes print signed);
- a run of lane COPYs of one scalar covering a register becomes `vdup[q]_n_s<bits>`.

(unlace `evmstorage`, default off) An EVM `sload`/`sstore` user op prints as a storage access, `storage[0x..]` for a constant slot, `mapping(key, slot)` when a `keccak256` user op computes the slot from a 64-byte preimage whose two words are stored in the hash's own block (a def-chain walk of at most six ops; `mapping(..)` with the slot operand otherwise, `array(..)` when the hash preimage is one 32-byte word), `storage(..)` for any other computed slot, and an `sstore` as an assignment (`crates/unlace-emit/src/p9_emit/evmstorage.rs`, `printc/` `op_evm_storage_ir`). The hash test is a heuristic and is printed-only.

(unlace `wideconst`, default on) A constant wider than 64 bits that the lifter built from
pieces prints as one hexadecimal literal (`crates/unlace-emit/src/p9_emit/wideconst.rs`).
A Varnode constant holds at most 64 bits, so a wider value stays an expression tree; EVM's
`PUSH20`/`PUSH32` lift a 7-byte and an 8-byte immediate and shift in the continuation bytes,
and the 160-bit address mask printed as `((ZEXT732(0xffffffffffffff) << 0x40 |
ZEXT832(0xffffffffffffffff)) << 0x28 | ZEXT532(0xffffffffff))`. At the top of
`op_push_ir_inner`, an `INT_LEFT` or `INT_OR` whose output is 9 to 32 bytes is evaluated
in 256-bit arithmetic over constants, `INT_ZEXT`s, constant `INT_LEFT`s and `INT_OR`s,
descending only through implied Varnodes (a named variable stops it), each result masked to
its Varnode's size; when the whole tree is constant, the hexadecimal literal is pushed as one
constant atom in place of the tree. `PIECE` is not folded: a two-word `CONCAT` of constants
is a Go or Swift pair, which keeps its form (the stage corpus pins those).

(unlace `selectmul`, default on) A select the lifter wrote as arithmetic prints as C's
conditional operator (`crates/unlace-emit/src/p9_emit/selectmul.rs`). SLEIGH has no
select, so a spec that picks one of two values without a branch computes
`a * zext(c) + b * zext(!c)`; TriCore's `ternary` macro (behind `sel`, `min`, `max`,
`sat`, `cmov`) does, and `min` printed `a1 * (unsigned int)(a1 < a0) + a0 * (unsigned
int)(a1 >= a0)`. Near the top of `op_push_ir_inner`, under a language with `?:`, an
`INT_ADD`, `INT_OR` or `INT_XOR` whose two inputs are implied `INT_MULT`s, each of a value
by an implied `INT_ZEXT` of a one-byte boolean, is printed as a select when the two booleans
are complements: one is the `BOOL_NEGATE` of the other, or they are `INT_EQUAL` and
`INT_NOTEQUAL` of the same operands (either order), or `INT_LESS`/`INT_LESSEQUAL` (or the
signed pair) with the operands swapped. Operands are the same when they are one Varnode or two
constants of equal size and value. Exactly one product is then non-zero, so the expression is
the value whose boolean holds. The `CONDITIONAL` token takes the condition (pushed in
condition context, so `x != 0` prints truthy), the value of its term, then the other value;
the condition is the strict compare or `!=` of the pair, the operand of a negation, or else
the first input's boolean. A term in a named variable, a float compare and a single
product (`a * zext(c)` with no complement) keep the arithmetic.

(unlace `strcmpfold`, default off) A compare against a short constant string that
the compiler inlined prints as the call it came from
(`crates/unlace-emit/src/p9_emit/strcmpfold.rs`, `printc/strcmpprint.rs`). When only
equality is asked and the buffer is known to hold the bytes, gcc's
`handle_builtin_string_cmp` (`tree-ssa-strlen.cc`) turns `strcmp` and `strncmp` into
`__builtin_memcmp_eq` over `min(n, strlen + 1)` bytes, and LLVM's `SimplifyLibCalls`
turns them into `memcmp` over the same count. With a constant count gcc's
`compare_by_pieces` (`expr.cc`) loads the widest pieces first and branches to one fail
label after each, letting the last piece overlap the one before on x86; LLVM's
`ExpandMemCmp` xors each load with its constant and ors the results into one compare
with zero (two loads to a block on x86-64, all of them on AArch64, whose backend makes
the test a `ccmp` chain). `strncmp(buf, "SH ", 3) == 0` on a `char buf[64]` printed as
`(*(unsigned short *)v2 == 0x4853) && (v2[2] == ' ')`, and `strncmp(buf, "PING", 4) == 0`
as `*(unsigned int *)v2 == 0x474e4950`.

Under C output the tests are looked for in three places: an `INT_EQUAL`, `INT_NOTEQUAL`,
`BOOL_AND` or `BOOL_OR` at the top of `op_push_ir_inner`; a structured condition block
(`emit_block_condition`) whose leaves, joined all by `&&` or all by `||`, are basic
blocks ending in a `CBRANCH`, each after the first printing nothing before its test;
and a `&&` or `||` of the C syntax tree (`nestedand`, `orexit`, `boolreturn`) over such
blocks. A test is walked through implied Varnodes only: `BOOL_AND` when every byte must
hold, `BOOL_OR` when one must not, `BOOL_NEGATE` swapping the two, and at the bottom an
`INT_EQUAL` or `INT_NOTEQUAL` of a term with a constant. A term is a read of a named
variable or a `LOAD`, narrowed by `SUBPIECE` or widened by `INT_ZEXT` (whose high bytes
the constant must leave zero), or, against zero, an `INT_OR` of such reads, each possibly
`INT_XOR`ed with or `INT_SUB`tracting a constant. A branch counts with the sense it
prints, its condition negated when the branch prints flipped. A `LOAD`'s address is walked through implied `CAST`, `COPY`,
constant `PTRADD` and `PTRSUB` and `INT_ADD` of a constant to the pointer it steps from.
Each read contributes the bytes it must hold, placed by the read's offset inside its
variable or from its pointer and ordered by the space's endianness.

The bytes fold only as one inlined string compare: every read is of the same variable,
an array of one-byte elements (`char`, a one-byte integer or `undefined1`: the type each
read's high carries need not be the declared one), or through the same pointer (one
variable, or one Varnode when the pointer is an expression) whose type points to bytes,
to `void` or to an array of bytes, or is an integer used as an address; together they
cover one run with no gap, inside the array when it is one; where reads overlap they hold the same byte; at least one read is wider
than a byte, so a test of single bytes is left as written; and every byte is printable
ASCII, tab, newline or carriage return, except that the last may be NUL. A run whose
only NUL is its last byte prints `strcmp(base, "text") == 0` without the NUL (gcc and
LLVM compare `strcmp`'s terminator, and `strncmp`'s when the bound reaches it); any
other run prints `strncmp(base, "text", n) == 0`, which holds for exactly the same bytes
as `memcmp` because the text has no NUL. A `||` chain or a negated test prints `!= 0`,
and a pending negation of the compare (`negatetoken`) swaps the relation. The base is
the variable's name, or `&name[k]` when the run starts at byte `k`, or the pointer,
`p + k` when the run starts `k` bytes past it. A part of a chain
that folds where the whole does not still prints as its own call, which compares the
same bytes. These keep their compares: a run across two variables (the frame layout
splits a buffer nothing indexes into one variable per compare), a read through a
pointer to a struct (a parameter whose reads recovered one, `a0->field_0x0`), an ordered result (gcc
subtracts byte by byte when the bound is at most 3, `inline_string_cmp`; LLVM
compares byte-swapped words), the tests after the first in gcc's 0/1 value form, whose
condition assigns the result between them (`(v2 != 0x4b4f) || (v1 = 0, v3[2])`, of which
only the first test folds), and 16-byte vector compares.

(unlace `cstringconst`, default on) A pointer-wide constant inside a string-literal
section prints as the literal there, whatever type it reaches the printer with
(`crates/unlace-emit/src/p9_emit/cstringconst.rs`). `pushConstant`
renders a constant as a quoted string only when its type is a pointer to a
character type, and `ActionConstantPtr` gives it that type only when a global
symbol covers the address; the string pass plants `char[N]` at literals of four
characters or more, so a short literal in the middle of a `__cstring` section
(`" ("`, `".SH"`, `")"`) has none, and a constant that reaches the printer as an
argument of a call through an untyped function pointer, or as a `void *` chosen
between a literal and what an untyped callee returns, printed as the integer
`0x28abe` or the address `&dat_28a62`. The linker says what those bytes are: a
Mach-O `__cstring` section (type `S_CSTRING_LITERALS`) holds nothing but
NUL-terminated string literals, and the bootstrap records its range on the
`Architecture` (`cstring_ranges`; empty on every other image, so the XML
datatest corpus never reaches it). An ELF `SHF_STRINGS|SHF_MERGE` section is not
taken: rustc gives a whole `.rodata` those flags with records inside it (the
`panicloc` fixture's `core::panic::Location`). `PrintC::push_vn_explicit_ir` consults
`literal_char` at two points: in the pointer arm, beside the `cfstrings` check,
for a pointer-typed constant whose pointee is not a character type; and ahead of
the integer path for a constant that is an argument of a call (`call_literal_char`:
slot 1 and up, reached directly or through a few copies and phis), since a value
compared, added or stored may be a plain integer that equals an address. The
integer arm also needs the constant to land on the first byte of a literal (the
section's first byte, or the byte after a NUL) and the callee's prototype not to
lock that argument to a scalar type: in a dylib at base 0 a `size_t` like the
`0x4000` of `setvbuf(fp, NULL, 0, 0x4000)` can fall inside `__cstring`, and
would otherwise print as the tail of whatever literal holds that byte. Both
reach `push_ptr_char_constant_ir`, which reads and escapes the bytes as for a
`char *` constant and declines when they are not a string. Off keeps the
integer or address.

(unlace `stringglobalnames`, default off) An unnamed global whose bytes are a C string
prints under a name taken from the string, as IDA does: `"hello world"` gives
`aHelloWorld`, so a pointer to it prints `&aHelloWorld` where `&dat_<addr>` would
(`crates/unlace-emit/src/p9_emit/stringglobalnames.rs`). `string_label` capitalises the
words of the text, drops non-alphanumeric bytes and reads `aEmpty` when nothing is left.
`string_at` reads the printable run from the global's address up to a NUL from the loaded
image, at least two bytes long and holding a letter or digit, and rejects a run longer than
256 bytes. `global_name` is the one spelling the printer's unnamed-global sites use
(the varnode leaf, the global-reference arm, `global_data_name` for the project header,
and the symbol-less location name), so the header and the body agree. Two globals holding
the same text get the same name: the printer does not uniquify them, which is why the option
is off by default. Off keeps `dat_<addr>`.

(unlace) **The ghidra-mode third style (Phase 3, DIV-77).** The ghidra-mode
process sets a separate `name_style_ghidra` flag alongside (not instead of)
the angr default; the resolver `Architecture::unlace_name_style` /
`ArchContext::unlace_name_style` gives it precedence at exactly the
ADDRESS-DERIVED fallback sites — an unresolved callee prints `FUN_%08x`
(`crates/unlace-middle/src/p4_calls/fspec.rs (fspec_printed_name)`),
an unnamed global `DAT_%08x` (`printc/ (unlace_global_data_name)`), a goto
target `LAB_%08x` (`printc/ (PrintC::block_label_name)`), the renderers in
`crates/unlace-middle/src/p0_knowledge/database.rs
(ghidra_function_name, ghidra_global_data_name, ghidra_label_name)` — because
the Java side's dynamic-name heuristics key on those spellings
(`isDynamicSymbolName`). Local/parameter naming keeps the angr scheme (the
only ported local-naming pass). Never set on the standalone path, so both
existing styles are byte-identical.

**Where names bind vs. where they render.** The *assignment* is a P6 pass —
`crates/unlace-bandb/src/p6_variables/coreaction_cleanup.rs
(ActionNameVars)` binds one name per HighVariable (symbol-derived where a
mapped/global symbol exists, e.g. the DIV-24 DWARF data-global names; the
sequential default otherwise) — and P9 only *consumes* the binding: the leaf
push of §9.2 renders every member of a HighVariable through the one bound
name, which is also what keeps a register/global copy-shadow merge reading as
a single variable. Recovered prototype inputs cross that boundary through
`Funcdata::link_proto_params`: an unnamed input is materialized as `aN` exactly
when `name_style_angr` is set, and otherwise as `param_N`, using the same
`unlace_materialized_param_name` helper as the signature and declaration
suppression paths. The test is deliberately the local-style flag rather than
`unlace_name_style`: GUI Ghidra mode sets its address-style override while leaving
`name_style_angr` on, so its parameters remain `aN`. An explicit nonempty
prototype name always wins. The angr scheme's second visible artifact is P9-owned: each
local declaration gains a trailing storage comment — `// rax` (register,
lowercased), `// stack - 0x10` (frame-relative signed offset), `// rdx:rax` (a
join value's register pieces), `// tmp` (an SSA temporary with no machine
home). `crates/unlace-bandb-base/src/p6_variables/varsources.rs` gathers
every member's machine storage and the storage retained when simplification
removed an equivalent copy. Distinct homes print once, in sorted order, separated
by ` | `: `// eax | ebx`. A register pair holding one split value keeps its
ordered `rdx:rax` spelling. A mapped object's address reference uses its Symbol
storage rather than the constant offset operand. `tmp` is used only when no
machine home survives. The declaration's storage diagnostics do not change
the earlier declaration-collapse decisions. Collapsed declarations combine the
homes of every HighVariable rendered through them. COPY and same-width
MULTIEQUAL inputs contribute unchanged values' homes, including a conditional
move's selected register, without following arithmetic or memory-address inputs.
Such an input that belongs to another variable reports its own frame offset, not
that variable's base: a register copied from the field at -0x80 of a record at
-0x98 says `stack - 0x80` (this also moves 10 of 4,908 functions' comments under
`--mode reliable`, e.g. `stack - 0x208` to `stack - 0x1c0`).
A global (an address in the default data or code space) is never a home of
a local: a local whose value was loaded from or stored to a global names only
its own storage, and the walk does not follow a COPY or MULTIEQUAL input that
is a global belonging to another variable. On coreutils `ls` `main` this
drops comments like `long *ptr; // ram 0x2b380 | rbx`, which said the local
lived in the global it was copied from; a variable that is itself a global
keeps its address.
Register copies used only to supply outgoing CALL or CALLIND arguments are
transport locations, so they do not contribute to a local's source comment.
`crates/unlace-bandb-base/src/p6_variables/calltransport.rs` checks that
the copy has an earlier home and reaches only argument slots whose ABI storage
matches that register. This keeps a saved register's home even when its only
readers forward the value to outgoing arguments. A reload from an existing
stack local can also be transport; the stack remains its source. A register
that first receives a load, arithmetic result, or call result remains a source
even if the value is later passed to a call. Copies also read by local
computation or a store remain homes. Parameters have no separate source comments.
`option namestyle ghidra` emits no storage comments or storage-tracking work.
DIV-5 re-pinned 185 of the 675 upstream datatest assertions
to the angr names; `option namestyle ghidra` reproduces the pre-DIV-5 bytes.

**(unlace) declhightype — the declared type is the merged variable's own.**
Walking HighVariables rather than the symbol table also decides *which type* a
declaration states. Upstream writes `sym->getType()`, and a symbol's type is the
merged HighVariable's — the type of the member Varnode
`HighVariable::getTypeRepresentative` picks as the most specialized, which is
also the type `ActionSetCasts` queried through `getHighTypeReadFacing` when it
decided whether each use in the body needed a cast. Declaration and body
therefore agree by construction. unlace instead reads the type off its
*declaration representative* — the first address-tied member, else member zero —
which is a different Varnode, and for a high whose members disagree the
declaration then states a type no use was ever checked against. The witness is
an obfuscated x86-64 dispatch loop that merges one RAX across the whole
function: a `char *`-returning call feeds `MOVSX EAX,byte ptr [RAX]`, the cast
machinery sees a one-byte pointee and leaves the dereference uncast, and the
declaration says `unsigned long long *` — so the same `*v9` reads eight bytes
past the object and drops the sign extension. unlace declares the type
representative's type (always on), which is the
`sym->getType()` upstream would have written
(`crates/unlace-bandb-base/src/p6_variables/declhightype.rs
(type_representative)`). It is presentation only: no cast, no statement and no
p-code moves. It applies only to a high the symbol table does not describe — a
mapped local keeps the declaration representative's type, because unlace does not
always type-lock the storage a symbol claims and the most specialized member of
a mapped local can be a transient the symbol never described. A whole mapped
local whose Symbol is type-locked (a DWARF or `--assert type` declaration) with
a boolean, integer, float or pointer type as wide as the declaration
representative, and that is not a parameter, declares that Symbol type instead
(`crates/unlace-emit/src/p9_emit/printc/
(locked_scalar_local_type)`), whatever this option says: merging can leave the
representative at a weaker type, such as `void *` for a gcc `-O0` DWARF
function-pointer local, which makes the indirect call through it invalid C.
`declared_variable_type` reports the same type, so the storage-transfer casts
agree with the declaration. A local that coalescing left with the Symbol's type
but no Symbol binding keeps that type only when one of its members is
type-locked to exactly that type and none is an input, persistent, global or
`&symbol` reference view; a recovered type with no locked member never imposes
a declaration. The declaration
representative still supplies the array adornment and the
composite mapped-symbol override, all of which outrank this.

**(unlace) signedness — an integer local is declared at the signedness its
operations ask for.** The declaration also states a *signedness*, and the type
lattice decides that in a way the body often contradicts. `Datatype::type_order`
ranks `SUB_UINT_PLAIN` (16) ahead of `SUB_INT_PLAIN` (17), so in
`get_local_type`'s "keep the most specific" fold one `uint` vote outranks every
`int` vote on the same Varnode, and no later phase re-decides (§5.1). On
optimized x86-64 those `uint` votes are structural rather than semantic: a
32-bit instruction zero-extends into its 64-bit register, and a strength-reduced
loop bound is masked and shifted — `INT_ZEXT`, `INT_AND`, `INT_RIGHT` and
`INT_XOR` each seed `TYPE_UINT` on both operands. A counter the source declared
`int` is therefore declared `unsigned int`, and `ActionSetCasts` writes the
signedness back at every comparison: `unsigned int v1;` … `if (0 <= (int)v1)` …
`while (v4 < (int)v1)`.

The option `signedness` (`upstream|auto|prefer-signed|prefer-unsigned`, default
`auto`) decides it at the declaration seam instead, from the operations the
body actually applies to the value
(`crates/unlace-emit/src/p9_emit/typeround.rs (plan)`). This is
TRex's *type rounding* (Bosamiya, Woo and Parno, USENIX Security 2025, §3.3.5):
signedness is not propagated, it is chosen once from the accumulated
size-tagged operation set, with a flag for the case nothing observed settles.
For each declared high of plain integer type the pass walks the operations
reachable from its *printed* (explicit) members and folds them into one verdict:
`INT_SLESS`, `INT_SLESSEQUAL`, `INT_SDIV`, `INT_SREM`, `INT_SRIGHT` (operand 0),
`INT_SEXT`, `INT_SCARRY` and `INT_SBORROW` demand signed; `INT_LESS`,
`INT_LESSEQUAL`, `INT_DIV`, `INT_REM`, `INT_RIGHT` (operand 0), `INT_ZEXT` and
`INT_CARRY` demand unsigned; a `CPUI_CAST` to a plain integer of the same width
is a demand for the type it casts to. `INT_LEFT` (operand 0) also pulls unsigned,
and it is the one entry in that list which is a stated **preference rather than a
soundness requirement**: `a << k` shifts the same bits into the same places under
either declaration, so it is not part of what makes a flip meaning-preserving. The rule is kept because a value the body ORs and shifts left
is a bit buffer, which C source spells unsigned, and because a signed `<<` is the
one otherwise-neutral operator `-fsanitize=undefined` reports; it is not kept
because `negative << k` is undefined, an argument that does not separate `<<`
from `+ - *`, whose signed overflow is undefined on the same footing and which
are neutral here. `auto` declares the value signed when every demand is signed and
unsigned when every demand is unsigned, and leaves it alone otherwise;
`prefer-signed` and `prefer-unsigned` additionally settle the no-demand case,
which is TRex's observation that C programmers write `int` when the signedness
does not matter. A *defining* operation votes but cannot veto, because a
definition converts at a fixed width and is bit-identical either way: the
divide-and-shift family (`INT_SDIV`, `INT_SREM`, `INT_SRIGHT` signed;
`INT_DIV`, `INT_REM`, `INT_RIGHT` unsigned) says what kind of number came out
and votes accordingly, while `INT_SEXT`, `INT_ZEXT` and `INT_2COMP` say nothing
at all — an extension describes the operand it widened, not the widened value,
so `int v = *p;` off an `unsigned char *` and `uintmax_t max = (long)(int)n;`
off a `movslq` are both ordinary C. Nothing else changes: no Varnode type, no
inference pass, no cast decision, and no prototype or symbol type — so the
`variables` JSON surface and every recovered signature are byte-identical, and
so is the whole output under `upstream`.

Which arm ships. `auto` is the default: it moves a declaration only when every
signedness-sensitive reader of the value agrees and nothing vetoes it, so the
only text it can change is that declaration and the casts the new declaration
makes into no-ops. That is what the evidence for the flip measures — 0 of 675
datatest assertions, PARITY OK on the stage corpus, and over twelve binaries
from nine projects at `-O0` and `-O2` — eight x86-64 and four 32-bit ARM
firmware images, 15,124 functions — 377 declaration flips and 443 cast tokens
dropped, none added, with no other hunk of any kind. `prefer-signed` is
the more faithful arm and stays opt-in: settling the unobserved values the way C
source does takes agreement with DWARF on 238 unstripped twins from 93.4% to
98.4% overall and from 71.9% to 94.8% at `-O2`, but it moves 7,081 declarations
image-wide, which is more than the datatest corpus can absorb as a default and
more than an unanimity argument covers. `prefer-unsigned` is the opposite
tie-break, kept as that arm's control and not recommended — 4 of its 40
DWARF-judged flips are right. `upstream` restores the declaration type inference
produced, byte for byte, which is what to select when diffing against upstream
Ghidra.

Soundness rests on the demand set covering every C construct whose meaning
depends on an operand's signedness — which is to say, on the *neutral* list being
signedness-independent. Everything the pass lets through is
signedness-independent at a fixed width — `+ - * & | ^ == !=`, unary `~` and
`-`, an assignment, a call argument, a `return`, a stored value, a truncation or
a concatenation — because two's-complement arithmetic and a same-width
conversion produce identical bits either way.

unlace's own cast strategy draws the same line, which corroborates the split
without proving it. The ordered comparisons, `/ %`, `>>` and the two extensions
pass `care_uint_int = true` to `CastStrategyC::cast_standard`
(`crates/unlace-emit/src/p9_emit/coreaction_casts.rs
(get_input_cast)`), and every op on the neutral list above passes `false` or
takes no cast at all. The demand set is a **superset** of that
`care_uint_int = true` set with one op held out: `INT_SCARRY`, `INT_SBORROW`,
`INT_CARRY`, `CPUI_CAST` and `INT_LEFT` all fall through to the dispatch's
default arm, which passes `care_uint_int = false`, and are demanded on anyway;
`FLOAT_INT2FLOAT` is the converse — it passes `care_uint_int = true` whenever the
operand's nonzero mask has its top bit set, and the pass vetoes it outright
rather than demanding on it, which is strictly stronger. Demanding on the carry
intrinsics and the cast anyway is an over-constraint, not a gap — a carry
intrinsic names its own signedness and a same-width cast prints a token that
establishes the type — and only ever declines a flip that might otherwise have
been made; `INT_LEFT` is the stated preference described above.

"At a fixed width" is a precondition of that list, not a turn of phrase, and it
is the third rule. C's integer promotions convert every operand narrower than
`int` to `int` *before* any of those operators runs, and which extension is
performed is read off the declaration, so below the promotion width nothing is
neutral: `(short)-1 == -1` is true while `(unsigned short)0xffff == -1` is a
constant false, and `+ - * & | ^ << == !=` all diverge the same way. The pass
therefore declines any high whose declared type is narrower than the promotion
width, whatever the operations say — and the promotion width that decides this
is **the `int` of the compiler that reads unlace's output, not the target's**.
Emitted C is read and compiled where `int` is 4 bytes however small the target
cspec's `<data_organization><integer_size>` is; that value is 2 on `avr8gcc`,
`avr8egcc`, `TI_MSP430`, `TI_MSP430X`, `CR16`, `PIC24` and `x86-16`, and reading
the guard off it would let a 2-byte local be re-signed on those targets and turn
an emitted `if (v1 != -1)` into a constant-true test. The floor is therefore
`max(4, TypeFactory::get_size_of_int())`
(`crates/unlace-emit/src/p9_emit/typeround.rs
(MIN_PROMOTION_SIZE)`), pinned on x86-64 by `tests/stages/signedness.toml`
and on a 2-byte-`int` target by `tests/stages/signedness-int16.toml`. A width change
*between* two integers is an explicit `INT_SEXT`/`INT_ZEXT` in p-code, so a
mixed-width expression is constrained by the extension op rather than slipping
through as neutral.

Two further rules close the gap between "this operation" and "the printed
expression". First, the walk follows *implied* results: `v + 1 < 0` prints as
one expression, so the C type of `v + 1`, and therefore whether the comparison
is signed, follows `v`'s declaration; an operation that keeps carrying the
operand's type extends the walk to its readers, and one whose result is a
declared variable of its own ends it. Some of the *demanding* operations carry
the operand's type as well — `>>` and `<<` print at the shiftee's promoted type
and `/ %` at the usual-arithmetic-conversion type of their operands — so those
record their demand and continue the walk, which is what keeps a second operator
further out (`(v << 3) >> 2`) from disagreeing unseen, while a comparison, a
cast-printing extension and a carry intrinsic stop it because their printed
result establishes a type of its own. Second, anything unclassified vetoes the
variable outright — a `LOAD` or `STORE` address, a `PTRADD`/`PTRSUB` index
(where `base[v]` really does differ between a signed and an unsigned `v`, and no
cast is inserted), any `FLOAT_*` operation, an indirect branch, a type-locked
member, and a `CPUI_CAST` whose target is anything but a plain integer of the
same width (a pointer, a float, a `char`, an enum, a typedef, a different
width). A flip is written only for a high that **owns its declaration line**. The
printer's candidate list is filtered to sole-named entries before any collapse
runs (`retain_sole_named`), because every collapse that follows — the
composite-Symbol retain, `collapse_symbol_decls`, `DeclDedup` and the
`local_name_aliases` group suppression — pairs two candidates rendering the same
name. Without that filter a flip on one high of such a group could move the
collapse's own key, splitting a declaration that used to collapse, or re-sign
the single line a *non*-flipped sibling's uses read through; with it, which
declarations exist is exactly what it was under `upstream`.

When a high does flip, each `CPUI_CAST` on it whose target is the very
type now declared is a no-op token and is dropped, which is the visible half of
the change: `if (0 <= (int)v1)` becomes `if (0 <= v1)`. The drop is authorized
only by the declaration the emitter actually wrote, so a mapped-symbol, array or
collapse override that takes the declared type back also takes the cast back.

**(unlace) castsign — the same rule for frame locals and pointer indexes.**
`signedness` leaves three places alone where the program compares a value only
signed, and those account for a quarter of the unsigned-to-signed casts unlace
printed in the 2026-09-23 cast census: `unsigned long v15; // stack - 0x60` …
`if (0 <= (long)v15)`. First, every high mapped onto a Symbol is skipped, and a
stack local *is* mapped onto its frame Symbol, at offset 0. Second, a
`PTRADD` index and a conversion to a pointer veto the variable. Third, a body
local one of whose members is an input (a slot or register read before any
write) is skipped as if it were a prototype parameter. With the option
`castsign` on, the pass admits all three
(`crates/unlace-emit/src/p9_emit/castsign.rs`,
consulted from `typeround.rs (plan)`), and the declaration and the casts
it makes no-ops change exactly as they do for a register local, under two
further conditions described below.

A frame local is admitted only when its high covers its Symbol whole: offset 0,
a Symbol type (if any) that is a plain integer of the declaration's width, and
no other high in the function printing the same name
(`castsign.rs (whole_slot_local)`). The last condition is what keeps an
address-taken local out. `&v15` is a high of its own bound to the same name,
and re-declaring `v15` would change the C type of `&v15` under a pointer that
was typed for the old declaration. A split slot is kept out by the same test.
No high bound to a type-locked Symbol is re-declared, whichever relaxation
admitted it (`castsign.rs (symbol_type_locked)`). A `--assert type`, a
DWARF local and a type committed from Ghidra each lock the Symbol, and the
member varnodes the evidence walk checks for a lock do not carry it, so the
test reads the Symbol itself: the naming pass's bind, a dynamic Symbol, and
the Symbol containing each address-tied member. A declared `unsigned long`
keeps its declaration and its `(long)` casts even when every reader is signed.
The declaration line is the one the printer writes from that high. The frame
Symbol's type is not changed, so the `variables` JSON surface still reports the
type inference chose for the slot. A `PTRADD` index at pointer width and a
conversion to a pointer of the value's own width are neutral readers
(`castsign.rs (neutral_reader)`). `p[v]` computes `p + v * size` modulo
the address width under either declaration, and the signed reading is the one
that keeps a negative index inside C's defined behaviour. gcc and clang convert
a same-width integer to a pointer by keeping its bits. A narrower index is
widened by an explicit `INT_SEXT`/`INT_ZEXT` before the `PTRADD`, and that
extension still constrains the variable. The input-member case needs no test
of its own: the printer declares only body locals, and `retain_sole_named`
drops every planned high it does not declare, signature parameters included.

**Arithmetic keeps an admitted variable unsigned**
(`castsign.rs (can_overflow)`). Re-declaring `v` signed does not only
remove the casts at its comparisons: every `v + k`, `v - k`, `v * k`, `-v` and
`v << k` the body prints then computes in the signed type, where it used to
compute in the unsigned one. Unsigned arithmetic wraps, which is what the
binary does; signed arithmetic is undefined on overflow, and gcc folds on that
assumption even at `-O0`, clang at `-O2`. `0 <= (long)(v1 - 1)` over a
`long v1` is treated as `0 < v1`, which is false at `v1 == LONG_MIN` where the
binary's `v1 - 1` is `LONG_MAX`; `v1 = v1 - 1, 0 <= v1` over a `long v1` exits
at once for the same `v1` under `-O2`, where the binary loops. So a high this option
admits (a frame local, a body local with an input member, or a verdict a
neutral reader decided) is left alone when any of those operators reads it,
directly or through the expression its value is printed into (the walk follows
implied values, as above). The operand position matters only for `<<`, whose
count is not the value shifted. `& | ^ ~`, a comparison, a truncation, an
assignment, a call argument, a store and a `return` cannot overflow and keep
the variable admissible. A same-width conversion from the old declaration's
type into the new one (`v = strtoul(...)` into a `long v`) is defined by gcc
and clang as the same bits.

**A wide literal keeps an admitted variable unsigned**
(`castsign.rs (wide_literal)`). The printer may spell a constant whose top
bit is set as an unsuffixed decimal: `3000000000` for a 4-byte constant,
`10000000000000000000` for an 8-byte one. In C that literal's type is wider than
the declaration (`long`, and a 128-bit type in gcc), so `v == 3000000000`
converts `v` to it. An `unsigned int v` is zero-extended, which is the 32-bit
comparison the binary makes; an `int v` is sign-extended, and the comparison is
false for every `v`. A `|` or `^` with such a literal, or whose result meets one
(`(v | 0x80000) == 10000000000000000000`), goes wrong the same way, and `&` is
treated alike. So a high this option admits is
left alone when a `==`, `!=`, `&`, `|` or `^` meets it, or the expression its
value is printed into, with a constant whose top bit is set, either as the other
operand or inside the expression the other operand is printed as (through
`+ - * / % & | ^ ~ << >>`). A hex literal of that value has the unsigned type of
the declaration's width and would convert correctly, but whether the printer
chooses hex depends on the constant's display format and on `integerformat`, so
every such constant vetoes. On the castbench corpus that leaves two
declarations unsigned that would otherwise be re-signed, both beside hex
literals: `ls` O2 `(v17 & v25) != 0xffffffffffffffff` (five casts) and `tar` O0
`v12 != 0xffffffffffffffff`.

**A flip must remove a cast** (`castsign.rs (drops_printed_cast)`). A high
this option admits is re-declared only when one of its declared members is read
by a `CPUI_CAST` to exactly the new declaration's type that prints today. A cast
whose value is only a call argument, the right side of an assignment or a
`return` may already be left out by `castimplied` (§9.1), so it does not count.
Anywhere else in an expression it prints, including under another conversion
(`SEXT816((long)v34)`, `(long)(int)v8`, `p[(int)v16]`): a same-width sign change
never preserves the value, so `castimplied` keeps it there. A flip that removes
nothing would change the declaration for no printed benefit.

A decision any of these relaxations made may only declare the value **signed**.
The census counts 20 signed-to-unsigned casts on locals against 526 the other
way, and IDA's opposite bias costs it 587 casts, so a mirror rule would buy
little and could overshoot. A value some reader needs unsigned keeps its
declaration: an unsigned comparison, a logical shift right, unsigned `/` or `%`,
or a zero-extension. That includes a zero-extension into a 64-bit return or a
varargs slot, where the high bits are read. Two uses were measured as unsigned
evidence and rejected. One is an argument to a type-locked `size_t` parameter:
gnulib's `idx_t` is signed and is passed to `realloc` and `memcpy` everywhere,
and counting such arguments cost 46 casts over the census corpus while getting
`xpalloc`'s `nbytes` wrong. The other is a store through an unsigned pointer,
whose pointee type inference usually took from the stored value itself. A
same-width conversion computes the same bits in both cases, so neither changes
what the C computes. Re-declaring the left side of an assignment would lose a
widening `castimplied` dropped because the spellings matched, so that rule also
accepts a re-signed declaration of the cast's width (§9.1). The option acts on C
output only. Rust has no implicit integer conversions, so `let mut v1: i64;` would
not accept the `u64` that `strlen` returns (`printc/ (emit_function_document)`
passes it only when the language's `integer_promotion` capability is set, the gate
`castimplied` uses). With the option off the output is byte-identical to
`signedness` alone. Pinned by
`tests/stages/castsign.toml` (pass 1 off, pass 2 on: a stack value
compared signed and used as `a0[v1]` is declared `int8`; an index the body
decrements, a logically shifted value and an address-taken stack value stay
unsigned in both passes; pass 3 maps the first value's slot `uint8`, and the
locked declaration keeps its casts), by a compiled round trip
(`unlace-cli/tests/decompile_all_cli/`,
`a_signed_only_variable_round_trips_through_the_printed_c`: the printed C is
built with gcc and clang at `-O0` and `-O2` and fed `2^63 - 1`, `2^63`,
`2^63 + 1` and the 32-bit edges, and every build must print what the fixture
binary prints; `castsign_eq_x86_64.c` compares values with `3000000000u` and
`10000000000000000000UL`, directly and after a `|`, and keeps them unsigned),
and by `castsign_leaves_a_locked_declaration_alone` in the
same file (a `--assert type` on a stack and a register local, and a DWARF local
declared `unsigned long`, stay unsigned with the option on).

What the rule reads is the compiler's instruction selection, not the source.
Where a compiler proved a `size_t` non-negative and emitted a signed compare on
it, `auto` declares that local signed and the source said unsigned. The walk
`auto` runs for a register local also treats `+ - *` as neutral, so a register
local it re-declares may be the operand of arithmetic the binary wraps: the
emitted C then computes what the binary computes when it is compiled with
`-fwrapv`, and may not without it at the edge of the range (gcc, and clang at
`-O2`, fold `(long)(v1 + 1) <= v1` over a `long v1` to false, where the binary
finds it true for `v1 == LONG_MAX`). Nor does that walk check wide literals: clang
`-O0` code that compares `ntohl(*p)` with `3000000000u` prints
`int v1; // eax` beside `if (v1 != 3000000000)`, false for every `v1`.
`castsign` does not extend either trade to the highs it admits (above). `docs/features/signedness/analysis.md`
carries the measured agreement rate against DWARF on unstripped binaries, which
is the number this option is judged on.

**(unlace) paramrefdecl — an `&parameter` reference is the parameter.** Because
the emitter walks HighVariables rather than the symbol table, it also has to
decide for itself which highs upstream would *not* have declared:
`PrintC::emitScopeVarDecls` is asked only for `no_category` symbols, so a
`function_parameter` symbol appears in the prototype and nowhere else. unlace
answers that by asking whether a `function_parameter` symbol contains the
storage of one of the high's member Varnodes — which is right for every high
that has storage of its own, and blind to a parameter whose address is the only
thing the body ever takes. A `&symbol` reference is carried as the offset
constant of a `PTRSUB(spacebase, off)` (§9.3), bound by
`ActionNameVars::linkSpacebaseSymbol` to the symbol owning the referenced frame
slot; when that slot is an incoming stack parameter the body never reads as a
value, every Varnode of the reference high lives in the constant space, the
storage test finds no parameter, and the high is declared in the body under the
name it took from the parameter symbol it is bound to. The result is a
signature parameter and a body local of the same name and different types in one
scope, which is not compilable C.

With `stackviews` enabled, a formal input and its reused body backing can have
identical stack geometry. A high containing an input and linked to the exact
`function_parameter` symbol remains a prototype parameter even if a container
query would select the body union. The prototype-name guard still applies.
This preserves the incoming value without declaring an uninitialized local
under a suffixed parameter name. A high linked to the backing has a distinct
symbol and keeps its body declaration.

`paramrefdecl.rs` (always on) supplies the missing half
of the same predicate, on symbol identity rather than storage: a high whose
bound symbol — the identity `linkSpacebaseSymbol` already recorded, unlace's
`HighVariable::unlace_ref_symbol` for upstream `Varnode::setSymbolReference` — has
category `function_parameter` is that parameter, so no declaration is emitted and
the `&a0` in the body resolves to the prototype's own `a0`
(`crates/unlace-emit/src/p9_emit/paramrefdecl.rs
(references_parameter_symbol)`). It is not a rename: the parameter is not
duplicated under a fresh identifier, the second object simply stops existing. The
skip inherits the storage arm's guard that the high's name is one of the
prototype's parameter names, so a symbol renamed out from under the prototype
keeps its declaration rather than becoming an undeclared variable, and a
reference to a `no_category` local (`&v7`) carries a different category and is
untouched. The same symbol identity answers the `variables` JSON surface, which
collects a parameter's uses by matching Varnodes against the parameter's storage
and so reported an address-taken parameter as unused while the emitted C showed
the reference; the reference is attributed to the parameter only when no
storage-backed or name-backed evidence was found
(`crates/unlace-emit/src/p9_emit/paramrefdecl.rs
(parameter_reference_varrefs)`). Without the identity test the distinct body
object survives, and the function-scope uniqueness invariant gives it a suffix
instead of re-declaring the parameter's identifier.

*(unlace perf)* Whether a high is a reference, piece or strict partial whose
declaration belongs to a same-named sibling (the whole symbol, the storage local
a `&symbol` reference points at, the group's owner) is answered from the
function's named highs grouped by name once per declaration walk, each group in
the high bank's own order (`printc/ (SameNamed)`). Each test walks only its
name's group instead of every high of the function, and finds the same first
sibling it found before. With the other GH-1034 fixes in, serde-hkx's 174 KB
deserializer drops from 238 s to 152 s, nearly all of it in these walks.

**(unlace) renumberlocals — Hex-Rays-style synthetic local numbering.** The naming pass gives an unnamed local the default spelling `v<N>` (`p6_variables/varmap.rs (pick_default_number)`), numbered in the order the naming pass met it, so a function can read `v3, v7, v12`. With `renumberlocals on` (default off; a readability choice, so it ships behind an option), `printc/ (PrintC::emit_local_var_decls)` renumbers those spellings before the sign plan and the collapses run: every declared synthetic name, taken in collection order, becomes `v1`, `v2`, ... in turn (`p9_emit/renumberlocals.rs (renumber_synthetic_locals)`). A spelling in the function's occupied set (parameters, call names) or a global the function references is skipped, and names that are not `v<digits>` are unchanged. Each renamed high is recorded in the local name overrides, so body references follow its declaration. The order is the collection order of the declarations, an approximation of first appearance; the sole returned local is named `result` (`sole_returned_high`), and an argument-register carrier (`a0` to `a7`) in a function with no parameters is named `v0` (`renumber_with_carriers`).

**(angr) dedupvardecls — collapsing duplicate declarations.** unlace's
declaration emitter walks HighVariables, not the upstream symbol table (which
declares each Symbol exactly once), so many scalar HighVariables sharing one
stack slot — all bound to the same name by the shared-storage naming — would
each emit a textually identical declaration line (x86_64/cvs `main` declared
one slot 166×). Composite symbols (arrays/structs/unions) are always collapsed
to one declaration per mapped symbol by an unconditional identity check in
`printc/ (PrintC::emit_local_var_decls)`; the scalar analogue is the option
`dedupvardecls` (default on since DIV-7; row `source_decompiler = "angr"` —
angr's variable recovery yields one variable per storage location, declared
once), which collapses in two steps.

*By symbol.* Several HighVariables whose declaration representatives resolve to
one containing `ScopeLocal` symbol, and that render the same identifier, are one
variable and emit one declaration — the invariant upstream gets for free by
walking the symbol table. The symbol behind a storage location is the
smallest entry containing its base byte — upstream `Funcdata::linkSymbol`'s own
query — ignoring the use-point exactly as the parameter-category query of §9.3
does (`crates/unlace-middle/src/p6_variables/varmap.rs
(ScopeLocal::containing_symbol_for_storage)`), and the survivor is the first in
emission order. When the collapsing highs *agree* about the slot's type, that
recovered type stands, being the sharper information. When they *disagree*, the
survivor declares the symbol's own type — upstream `emitVarDecl` declares
`sym->getType()` — unless the symbol's type is narrower than the widest storage
the group covers, in which case the widest member wins. unlace's `ScopeLocal`
ranges can be narrower than the accesses that reach them, and a declaration
smaller than the object the body writes through would be a new defect rather
than a faithful one.

*By rendered line.* A declaration is then suppressed when its fully rendered
signature — final declarator type and its post-name suffix, name, array
adornment, and (under angr naming) the storage comment — is byte-identical to
one already emitted *for the same object*
(`crates/unlace-emit/src/p9_emit/dedupvardecls.rs
(DeclDedup)`). The object is the local Symbol the naming pass bound the high to,
or, for an `&symbol` reference high whose only storage is the `PTRSUB` offset
constant, the Symbol it points at; a high bound to neither is its own object
(`dedupvardecls.rs (DeclIdentity::of)`). The references are what this
step still collapses: two `&v30` operands of one stack slot are two highs that
the storage query of the symbol step cannot see, and suffixing one would make
the body take the address of a second object. Identical text alone is not
enough. Two register or temporary highs that took the same name from a
recommendation are two variables, and one declaration for both made the body
write through whichever was assigned last (#762). Keyed on identity, the lines
survive and the uniquifier below suffixes the second.

*By overlap group.* Register aliases can form a `VariableGroup` without any
mapped `ScopeLocal` Symbol: for example, separate AL and AH highs plus the AX
high that covers both. When exactly one declared piece contains every other
piece and all carry the same recovered name, only that whole-value high is
declared. References to the suppressed subpieces resolve through the whole
owner, so the byte writes render as `v4._0_1_` / `v4._1_1_` against one
`undefined2 v4` declaration. An absent or ambiguous whole cover does not trigger
this collapse, and differing user/debug names are never merged. If such grouped
pieces still collide after every semantic collapse, each is instead suffixed and
its access is rendered relative to its own piece-sized declaration (never, for
example, `byte_2._1_1_` against a one-byte object).

After the semantic and rendered-line collapses, declaration identifiers are
made unconditionally unique within the C function scope. The allocator reserves
parameter names, every original local spelling, every snapshotted global-symbol
name, and every rendered direct-callee name; it keeps the first available
spelling and gives any genuinely distinct collision a deterministic `_N`
suffix. Reserving the non-locals prevents a generated `value_1` declaration from
capturing an existing `value_1` global access or direct call. The chosen spelling
is keyed by HighVariable and used by every body reference path as well as its
declaration; existing parameter, user/debug, Ghidra-style, global, and callee
names remain authoritative.

A suffix must reach every high that prints the renamed object, not only the one
that kept the declaration line. So each high the walk declares through another
records that other high as its owner, and before suffixing, every owner chain is
followed to the declaration that finally survived
(`printc/ (PrintC::settle_local_name_aliases)`); body references then read that
declaration's spelling (`printc/ (PrintC::emitted_high_name)`). The owners are:
the survivor of every collapse above; for a struct piece (a by-value struct
argument rebuilt from registers has no declaration per field), the root in its
VariableGroup; for a scalar partial view, the high in its VariableGroup that
covers the whole Symbol at full width (`printc/ (owner_in_group)`); and for an
`&symbol` reference, the storage high bound to the local Symbol it points at
(`printc/ (reference_owner)`). An owner is never a global's high, and a
reference with no local Symbol, which is a reference to a global, has no owner,
so a global's accesses keep the global's name even when a local of the same
name is suffixed. A piece, a partial view and a reference each point at a high
of another kind (a root, a full-width whole, a storage high), and a collapsed
declaration points at one that survived the same collapse, so a chain never
revisits a high; if one did, its highs would keep their own names rather than
borrow another's. Without the
owners, a local struct named like a global was declared `obj_1` while its field
stores still printed `obj.a = ...` and wrote the global, a stack slot declared
`perf_ret_1` was still read as `(int4)perf_ret`, the global, and after a rename
gave two stack slots one name `&v2` kept printing the other slot's address. An
owner always carries the name of the high that points at it, so nothing changes
unless the owner is suffixed.

The name allocator stores each spelling once, either reserved for a future
declaration or assigned with its next suffix counter. It uses only keyed lookup;
the caller's declaration order, never hash iteration, decides who receives each
name. This replaces separate reserved-name, used-name and suffix-counter maps
without changing the first-free-suffix rule.

Duplicate-name counting borrows the declaration strings and releases those
borrows before suffix assignment mutates names. The allocator consumes borrowed
names directly and owns its reserved keys, without an intermediate string-copy
vector. Rendered-signature deduplication likewise observes only set membership;
caller order determines which declaration is retained.

Partial covers of a mapped scalar are suppressed only when another
HighVariable with the same name actually represents the whole storage: its
first member is non-constant, starts at symbol offset zero, and has the symbol's
full width (`printc/ (high_name_has_scalar_whole_sibling)`). A constant
`PTRSUB` offset bound to `&local` also carries the symbol's name and full width,
but its declaration is filtered as an address reference; treating that constant
as the whole sibling would suppress every real partial and leave `local` used
without any declaration. When no whole storage high exists, the partials reach
the symbol-keyed collapse above, which retains one declaration for the shared
name.

The symbol step is what makes the collapse total for a *mapped* slot. The line
step alone left one stack slot declared twice under one name with two types
whenever two of its live ranges did not merge and recovered different types
(DIV-52), which is not compilable C and which no rendered-line key can catch.
No collapse can remove the last declaration of a referenced name: the symbol
step requires the identifier to match, the line step requires the whole line and
the object to match, and the overlap step requires a declared unique whole owner. `option
dedupvardecls off` restores the one-line-per-HighVariable behavior for the two
option-controlled collapses; overlap-owner collapsing and collision suffixing
remain active because unique, correctly bound C identifiers are an output
validity invariant rather than a presentation choice.

**(unlace) declorder — the order the declarations print in.** The collapses
and the suffix allocation above walk the locals sorted by name, a plain string
sort under which every two-digit name lands between `v1` and `v2`: a function
with eleven numbered locals declared `v1, v10, v11, v2, ..., v9`. Once the
final spellings are known, and only then, the option `declorder` (P9
`naming-policy`, default `natural`) reorders the surviving declarations
(`crates/unlace-emit/src/p9_emit/declorder.rs (order_decls)`).
`natural` compares two names character by character, except that where both
have an ASCII digit run at the same position the runs compare by numeric
value: leading zeros dropped, then the shorter run first, then digit by digit,
so no run is too long to compare. Two names whose runs differ only in leading
zeros fall back to plain string order, which keeps the order total and agrees
with name equality (`declorder.rs (natural_cmp)`). The same eleven locals
then declare `v1, v2, ..., v9, v10, v11`, the order IDA declares its numbered
locals in. Because the reorder runs after the collapses and the suffixes, the
choice of which declaration survives a collapse and which spelling takes a
suffix is the name-sorted one either way; only the order of the declaration
lines changes. The reorder applies to angr-style names, the default
`namestyle`: Ghidra-style names carry hexadecimal offsets (`local_1c`,
`uStack_a8`) that a decimal comparison would scramble, so under
`namestyle ghidra` the declarations keep the string order. `option declorder
name` keeps the string order everywhere.

**(unlace) cppshortnames — standard C++ names as a programmer writes them.**
A demangled or DWARF type name spells every inline namespace and default
template argument (`std::__cxx11::basic_string<char, std::char_traits<char>,
std::allocator<char> >`). The option `cppshortnames` (P9 `naming-policy`,
default off) respells such a name where the printer writes it, and nothing
else: the type, its Symbol and every directive keep the full name
(`crates/unlace-emit/src/p9_emit/cppshortnames.rs (short_type)`). The C
declarator speller asks for the short form of a named base type when the
option is on. The name is parsed into template argument lists (split at
top-level commas; brackets, parentheses and square brackets nest) and rebuilt
bottom-up. An inline namespace right after a `std` component (`__cxx11`,
`__1`, `__2`, `__ndk1`) goes. MSVC's `class`/`struct`/`union`/`enum` argument
tags go. A character template whose remaining arguments are exactly its
defaults (`std::char_traits<C>`, and for the string, string-buffer and string
stream templates `std::allocator<C>`) becomes its alias: `basic_string` and
`basic_string_view` over any of the five character types (`std::string`,
`std::u16string_view`), and the stream and buffer templates over `char` and
`wchar_t` (`std::ostream`, `std::wifstream`). An unqualified DWARF name needs at
least one default argument to count as the standard template. A standard
container (`vector`, `deque`, `list`, `forward_list`, the ordered and
unordered sets and maps, `unique_ptr`) drops trailing arguments while the last
is `std::allocator`, `std::char_traits`, `std::less`, `std::equal_to`,
`std::hash` or `std::default_delete` of its first argument, or of
`std::pair<K const, V>` over its first two; it keeps at least one argument. A
rewritten name joins arguments with `, ` and closes nested lists as `>>`. A name
more than 32 levels deep, longer than 4 KiB, or with unbalanced brackets is
printed as it is. The namespaces printed in front of a declared or called
function lose an inline namespace after `std` too
(`cppshortnames.rs (short_scopes)`), and so does a function name that
carries its whole demangled path, as every name of a standalone load does
(`std::__cxx11::basic_string::_M_append` prints
`std::basic_string::_M_append`; `cppshortnames.rs (function_name)`). A scope keeps `basic_string`,
because the demangled symbol name no longer has the template arguments that
would tell `std::string` from `std::wstring`.

**(unlace) cpplambda — a lambda's closure class prints as `lambda`.** A lambda's
class has no source name, so a demangler spells it as a brace group carrying its
parameter list and a counter (`main::{lambda(int)#1}::operator()`). With `cpplambda`
on (P9 `naming-policy`, default off), `cppshortnames.rs (function_name)` rewrites
each such group in a printed function name to `lambda` (`main::lambda::operator()`),
through `cppshortnames.rs (short_lambda)`. The rewrite matches the demangled marker
`{lambda(` that the detector `analyzers/demangle/lambda.rs (is_lambda_closure)` also
keys on. It touches only the printed name: the symbol keeps the demangled name, and
so does every type and directive. A clang `$_<n>` closure name is detected but not
rewritten.

## 9.4 Strings & comments

**String literals.** A constant pointer whose target type is a character type
triggers the string probe at the leaf push (§9.2): resolve the constant to an
address in the default data space, require the location to be **read-only**
in the global scope (writable data may have changed since load — refuse to
print a literal), then ask the string manager for decoded bytes and emit the
escaped, quoted literal — with an `L` prefix for wide characters and, when the
literal was clipped, the terminator `..." /* TRUNCATED STRING LITERAL */`
(`printc/ (PrintC::push_ptr_char_constant_ir, PrintC::print_character_constant)`).
On any refusal the constant falls back to the ordinary integer render, so a
wrong guess costs readability, never correctness. The manager itself —
`crates/unlace-middle/src/p0_knowledge/stringmanage.rs
(StringManagerUnicode)`, one shared instance per Architecture with a
2048-character budget — pulls loadimage bytes 32 at a time until it finds a
character-width-aligned NUL (no terminator within budget, or unreadable
memory ⇒ not a string), validates the whole buffer as UTF-8/UTF-16/UTF-32 by
element width (any invalid codepoint or unpaired surrogate rejects the entire
literal), re-encodes to UTF-8, and caches the result — including negative
results — keyed by address and the complete decode mode (character width plus
opaque-string status), so one interpretation cannot supply the cached result
for another regardless of function-decompilation order. The decode mode is
marshalled with the result; legacy entries without it are not cache hits
(`stringmanage.rs (StringManagerUnicode::get_string_data)`). Rendering escapes per codepoint:
`printlanguage.rs (unicode_needs_escape)` classifies control characters,
separators, bidi markers, surrogates and private-use ranges as escape-worthy,
and `printc/ (print_unicode)` emits the named C escapes then falls to `print_char_hex_escape`, which emits only `\x` (zero-padded to 2/4/8 hex digits by codepoint magnitude). Internal strings
(not in the loadimage) can be registered under a constant-space hash address
and resolve through the same cache.
Inside a double-quoted string literal, `printc/ (print_unicode_in_string)` writes a single quote unescaped; char literals still escape it as `\'` (`print_unicode`).

**Bounded literals** (unlace, `printc/ (bounded_char_array)`). A Rust or Go
literal committed as a length-bounded `char[N]` (chapter 01's `fatstrrecords`
and `strcodelen`) has no NUL, and the next literal follows it directly. Read to
a NUL, it would print glued to its neighbours. So when the address is the start
of a NUL-free `char[N]` data symbol, the printer prints exactly those N bytes.
A NUL-terminated read that reaches the start of such a symbol also ends there,
because the next literal begins at that byte. A NUL-terminated `char[N]`, such
as a tail-merged C string, never cuts a read.

When `globalarrayanchor` is enabled, `ActionConstantPtr` records its per-function
pass count for the P3 folding guard (§3.5). Reset activates this count only for
a scheduled action with the option on; functions without that action leave the
guard inactive. The fourth pass releases its hold on unresolved array-base
constants.

The probe's entry condition is a **type**, not a detected string boundary: the
manager reads from whatever address it is handed, so the whole question is
whether the constant arrived carrying a character-pointer type. Type inference
supplies that for a typed callee parameter, and for a constant that hits the
start of a detected literal `ActionConstantPtr` supplies it via the global
spacebase reference. (ida) The remaining case is a pointer into the **interior**
of a read-only character array — how a compiler that merges string constants
shares one literal's tail (`"coreutils"` is stored only as bytes 4.. of
`"GNU coreutils"`; `"%s"` as the tail of `"%s: %s"`). `ActionConstantPtr`
recognizes it — upstream deliberately relaxes its exact-hit requirement for
character arrays — but the reference it builds for an interior hit is a spacebase
`PTRSUB` plus an `INT_ADD` of the residual, and constant folding collapses the
pair straight back to the bare constant, discarding the type; the exact-start
case survives only because its residual is zero. Upstream repairs this later
(`RulePtrsubCharConstant` rewrites the reference into a typed constant); unlace
instead types the constant where the evidence already exists — the covering
symbol is a character-printable array, which is stronger proof than inspecting
the bytes — and leaves the exact-hit path untouched
(`crates/unlace-emit/src/p9_emit/coreaction_render.rs
(ActionConstantPtr)`). Everything after that is the ordinary probe, including its
fallback: if the address turns out not to be read-only, or the bytes do not
decode, the constant prints as an integer exactly as before.

**The Swift string object.** Swift passes a string literal of 16 bytes or more
(a shorter one is packed into the words themselves) as two words: its count with
flags, and an object word holding the literal's address minus 32, tagged in bit
63. When the tag is ORed in after a join, constant folding leaves the untagged
object as a bare constant. Large literals are 16-byte aligned, so that constant
is the start of, or a point inside, the literal stored before, and either arm
above would print that other literal's text. `ActionConstantPtr` therefore
leaves a constant as a number when
`crates/unlace-emit/src/p9_emit/swiftstrobj.rs
(is_string_object)` holds: every use of it, followed through COPY, MULTIEQUAL
and INDIRECT, is an INT_OR with `0x8000000000000000`, and the 16 bytes 32 past
it are read-only, hold no NUL and read as UTF-8. It then prints as an address,
as the object already does when the tag folds into the same constant. A literal
address biased only after the join reaches an INT_ADD first, so it keeps its
literal and prints as `&v[-0x20] | 0x8000000000000000`. The check does not
consult the `sourcelang` fact: the shape it needs is specific to Swift, it costs
one use lookup on a constant that is not shaped like it, and a bytechunk image
carries no detected language.

**The zero-character literal.** The probe's accept test is the string manager's
`is_string`, and that answers yes for *any* read-only location whose first
character-width unit is a NUL: `stringmanage.rs
(StringManager::check_characters)` walks only as far as the first terminator, so
for a zero-length string it validates zero characters and can reject nothing.
A pointer into a binary blob that happens to open with a row of zeroes therefore
passes the probe and renders `p = ""` — a token that names no byte of the image,
in place of the address, which was the only thing in the statement a reader
could follow.

Emptiness alone is not the tell, though, and this is where a narrower rule goes
wrong: `setlocale(6,"")` is idiomatic C, and a linker that merges string
constants stores a program's only `""` as the tail NUL of some other literal, so
the empty string is *real* there and the address would be the worse render.
What separates the two is the evidence the emptiness test never looked at — the
bytes *past* the terminator. A genuine `""` is followed by the next literal in
the table (`00 00 00 65 72 72 6f 72 20 69 6e 20 72 65 67 75`, the `""` `nl`
hands `setlocale`); a blob pointer is followed by bytes no C string holds
(`00 00 00 00 00 00 00 00 00 77 df 77 ff fd ff 7f`). **(unlace) emptystrconst**
(always on, `crates/unlace-emit/src/p9_emit/emptystrconst.rs
(declines_literal, reads_as_string_data)`) reads sixteen bytes at the constant
and declines the literal only when the escape walk emitted no characters *and*
those bytes positively contradict string data: skip the terminator run, walk the
next run up to its NUL, and reject if any byte in it is outside printable ASCII
and `\t`/`\n`/`\r`. The constant then falls through to the ordinary casted-hex
print. It is a falsification test on purpose, so everything it cannot judge keeps
the upstream literal — a window of nothing but NULs (padding at the end of a
section), a run that reaches the window's end still spelling text, an address
whose neighbourhood is unreadable, and of course any literal with even one
character of its own (`"\n"`, `"%"`). Only the first run after the terminator is
judged: `du`'s `fts_alloc(sp,"",0)` opens the table `"" "." ".."` and keeps its
quotes even though relocation bytes follow four bytes later. Turning the option
off restores the empty literal in every case. What
this does **not** repair is the reason the blob pointer carried a
character-pointer type in the first place: it shared a merged live range with a
genuine `char *` parameter (§6), and the probe is doing what it is supposed to do
for a `char *` constant once that type is established.

**An indexed table is a literal only when the index stays inside it.** With
`elemptr` on (05-types §5.2), a character-pointer constant that is the base of a
`PTRADD` indexed by a computed value is probed with the index's largest value
(`crates/unlace-bandb-core/src/p5_types/elemptr.rs
(literal_index_bound)`): a zero-extended byte is at most 255, a mask is at most
its mask, an unsigned remainder is less than its divisor, and anything else is
unbounded. `push_ptr_char_constant_ir` keeps the literal only when that bound is
at most the literal's character count — its NUL is the last byte still inside it
— because the C `"..."[x]` reads the literal, not the image. A table the string
probe accepts as text ends at its first zero byte and the table does not: findutils'
and tar's `get_date` parsers index bison tables (`yycheck`, `yytable`) that printed as `"\x05"[v0]` and a 110-byte
escape string indexed by the parser state, and coreutils `sort` indexes a
256-byte table whose first byte is zero, which printed `""[*v15._0_8_]`. So an
unbounded index declines the literal too. The bound is consulted only for a
constant `elemptr` itself typed (`Funcdata::unlace_elemptr_typed_constant`): a
character array another pass already recovered keeps the spelling it had
(`sort`'s `"CCc"[v21]`, `tar`'s base64 alphabet, `&" %s"[v0]`). Any other
literal, this one's and a read-only character-array symbol's alike, is declined
when a term of its computed index steps past its last character
(`elemptr.rs (computed_index_step)`: the largest constant factor of a term of
the index, `x * 3`, `x << 2` or the `j * 10` of `i + j * 10`, times the element
size): such an index reads the rows of a table, never the literal. gcc torture's `static const char a[2][3] = { "1", "12" }`
read as `strlen(a[v1])` printed `strlen(&"1"[(long)dat_4010 * 3])`, which a
recompiled program reads past the two-byte literal. A declined
literal falls through to the address, and so to the array name `globalref` gives
it (§9.9). A constant whose character-pointer type comes from `elemptr` alone —
it reaches, through copies and merges, a pointer the rule typed or a callee's
parameter the rule typed and stated, and nothing reads it as a C string — never
prints as a literal (`elemptr.rs (reaches_element_pointer)`, 05-types
§5.2): the reader indexes the bytes and may take more than a literal ending at
the first zero byte holds. The upstream symbol path (a read-only character-array symbol) does
not consult the bound, only that step.

**A character pointer the probe declines is still an address.** When the bytes
at a `char *` constant do not decode as a string — the GB18030 quote glyphs
gnulib's `gettext_quote` returns (`a1 07 65 00`) are the common case — the
constant falls through to the pointer arm's casted-hex print, and with
`globalref` on (§9.9) to `&dat_<addr>` declared `char`.

**Comments.** Comments reach the output through the P0 knowledge plane, never
inline in the IR: analysis passes call `crates/unlace-middle/src/substrate/funcdata.rs
(Funcdata::warning, Funcdata::warning_header)` — buffered per function, then
flushed by the decompile drive into the Architecture-wide comment database
`crates/unlace-middle/src/infra/architecture.rs (CommentDatabase)`
with byte-exact de-duplication (same function, address, and text ⇒ dropped),
so re-decompilation never doubles a warning. At print time
`printc/ (PrintC::setup_comments)` loads the function's comments into the
sorter `crates/unlace-middle/src/substrate/comment.rs (CommentSorter)`,
which bins each comment by the basic block containing its address and orders
it against the block's ops; the body emitters then interleave them — each
statement flushes the comments sorted before it (`printc/
(PrintC::emit_comment_group)`), and a construct that folds several blocks onto
one line (an `if` header) pre-flushes its whole subtree so no comment can land
mid-expression (`printc/ (PrintC::emit_comment_block_tree)`), forcing the
pending `else if` brace when it does. Which categories display is a
`PrintContext` default (`printlanguage.rs
(PrintContext::reset_defaults_internal)`): header + warning-header types
render as `/* ... */` lines above the prototype, user and warning types inside
the body at the 20-column comment indent; a comment is marked emitted after
printing so overlapping windows never repeat it.

### Non-null parameter comments (`nonnullparam`)

With `option nonnullparam on` the printer adds a `/* non-null: <p> is dereferenced before any branch */` comment above the first statement that dereferences a parameter in the entry block, before any conditional branch or indirect jump. The scan walks the function's live operations in address order, follows `COPY` chains from a parameter, and matches the parameter to the prototype input whose storage the varnode is (so a callee-saved register read on entry is skipped). It reports each parameter once. The comment is added to the print-time comment database only and changes no printed code. The printer keys comments by address, so the hint anchors on the statement that prints the value the load produces: the load's output is followed through implied temporaries to the op that prints it (`statement_root`), since a load can sit in an earlier statement than its use. The option is off by default, because the inference assumes the dereference traps on NULL. Implementation: `crates/unlace-emit/src/p9_emit/nonnullparamhint.rs`, hooked from `PrintC::setup_comments`.

## 9.5 Pointer & array notation

**(unlace) arraynotation** — the second GH-558 decision (its registry row
records `ghidra-upstream` because the upstream *issue*, not upstream code,
motivated it; the implementation is unlace-original). A scaled pointer-add
(`PTRADD`) has three renders, decided at `printc/ (PrintC::op_ptradd_ir)`:
inside a load/store context (the `print_load_value`/`print_store_value`
modifier is set, i.e. the pointer is being dereferenced) it is always the
subscript `base[index]` — that is upstream behavior and not optional; a
*standalone* PTRADD — the address value itself, passed to a call or stored —
is upstream `base + index`, and unlace's `option arraynotation` (default **on**,
DIV-2 lineage; option struct in
`crates/unlace-emit/src/p9_emit/arraynotation.rs
(OptionArrayNotation)`, the flag on `printc/ (PrintCOptions)`) renders it
`&base[index]` instead, keeping the element-typed reading — implemented as
two ordinary RPN tokens (address-of wrapping a subscript), so the surrounding
expression parenthesizes through the normal §9.2 precedence predicate. The
display-side relatives follow the same philosophy — a
symbol-mapped array access renders `name[index]` with the index in its
natural base, and a spacebase reference to a mapped local renders `&a` /
`&myval.b` through the PTRSUB symbol markup (§9.2's partial-symbol walk).
Flip `off` for consumers that diff against raw pointer arithmetic
([docs/options.md](../options.md)); the toggle is per-render and pure
presentation.

**(unlace) containerof** — the container idiom (default **off**, C output only;
`crates/unlace-emit/src/p9_emit/containerof.rs (PrintC::push_container_of)`,
tried first in `printc/ (PrintC::op_type_cast_ir_with)`). A CAST to `S *` whose
operand is printed inline and is made of constant steps from a pointer `p`
(`PTRADD` with a constant index, `PTRSUB`, `INT_ADD` of a constant, `INT_SUB`,
`CAST`, `COPY`; at most nine) is the container idiom when the steps sum to `-K`,
`0 < K < sizeof(S)`, and `S` (a named, complete struct) has a member starting
`K` bytes in. When `p` points to a struct, the member must be of that struct
type: the search walks nested struct members and prints the dotted path
(`in.node`), and gives up when `K` lands inside a member of another type. The CAST
then prints `container_of(p, S, m)` instead of `(S *)&p[-1]`; under `on` the name
is `CONTAINING_RECORD` on a Windows image (a Windows compiler spec or a Windows
user-mode PE), and `container_of`/`containing_record` fix it. The IR does not
change (`tests/stages/containerof.toml`).

## 9.6 Alternate languages

**(unlace) The output-language plane.** The C++ tree unlace was ported from selected a
back-end through a `PrintLanguageCapability` registry over a three-level hierarchy
(`PrintLanguage` → `PrintC` → `PrintJava : public PrintC`); the port flattened
that into one concrete `PrintC`. unlace re-erects the seam by **parameterizing** the
single emitter rather than growing a second one: `PrintC` carries one `out_lang`
field, and every language-varying site reads a `&'static` policy object through
`printc/ (PrintC::lang)` instead of naming a `keywords::`/`tokens::` constant.
The RPN driver, the op emitters, `parentheses`, the cast plumbing, the comment
sorter and the markup back-end are shared verbatim — there is no duplicated
emitter, which is what keeps one implementation of "emit an `if`" as languages are
added.

Three artifacts make up the plane, all in
`crates/unlace-emit/src/p9_emit/`:

- **`lang.rs`** — `OutLang` (the selector), `LangProfile` (the surface
  vocabulary: the keyword and punctuation spellings the emitters use, plus the
  `OpToken`s whose *spelling* varies; the ~40 arithmetic/comparison/shift tokens
  are identical in every language unlace targets and stay in `printc/ (tokens)`),
  and `LangCaps` — **what the emitter is allowed to produce**. `LangCaps` is what
  lets a language that cannot express a construct never be handed one, instead of
  the operator being asked to flip the unlace rendering defaults that would produce
  it (`truthycond`'s implicit-bool condition, `braceelide`'s braceless body,
  `condfold`'s comma operand, `nullprinting`'s `NULL`). Its load-bearing member is
  `switch_captures_break`: a C `switch` captures a bare `break`, which is why
  `p8_structure/loopbreak_recovery.rs` legitimately retags a
  goto-to-switch-exit as `f_break_goto` (§8.3); a language whose switch does *not*
  capture `break` must re-resolve that scope or emit a jump to the wrong place.
  A direct case edge marked `f_break_goto` is precisely an empty switch-exit
  arm. `langrust.rs (PrintC::emit_match_arm_rust)` emits its pattern and
  empty body without a transfer statement. Rust leaves the match naturally;
  a bare `break` would instead leave an enclosing loop or fail to compile when
  there is no loop. Shared case labels retain their common empty arm. Other
  case transfers and breaks emitted inside actual loop bodies retain their
  existing handling. This corrects Rust emission without changing C or Go
  output, the recovered control-flow graph, or the option catalog.
- **`langtypes.rs`** — `TypeSpeller` and `SpellCtx`. Type *recovery* (P5) is
  language-independent; only the spelling differs, and it lives in the printer for
  the reason `ctypes.rs` records: `Datatype::hash_name` makes the registered
  name determine the type id, so renaming the interned core types would break the
  Ghidra wire protocol. `SpellCtx` is the former `RealTypeCtx` — `Copy`, already
  threaded through every declarator chokepoint — now also carrying the language, so
  the free-function declarator family reaches its speller with no new parameter.
  `TypeSpeller::declarator` is documented as `<front><name><back>` rather than
  promising a meaningful `back`, because the front/back split is a C-ism: C
  declarators wrap the identifier (`int4 (*a)[1]`) where other languages' types are
  pure prefixes.
- **`p4_calls/langabi.rs`** — `LangAbi`, the ABI seam. It owns one decision,
  consulted by the Rust prototype emitter: which `extern` a signature declares.
  Rust declares `extern "C"` exactly when the prototype is variadic (rustc admits
  a C-variadic on nothing else) and otherwise nothing, which means the
  unspellable default `extern "Rust"`. Chapter [04](04-calls-and-prototypes.md)
  explains why the axis is thin and what a third language would add.
- **`langc.rs`** — `CSpeller`, the c-language policy object. It carries the
  declarator algorithm transcribed from `pushTypeStart`/`pushTypeEnd`/
  `buildTypeStack` and the `realtypes`/`ctypes` relabelling (DIV-5/DIV-6), moved
  verbatim out of `printc/`, which keeps thin dispatchers.

  C declarator modifiers are consumed outermost-to-base around the identifier.
  A pointer prefixes the declarator; a later array postfix groups the complete
  accumulated declarator before appending its suffix.  Thus a pointer to an
  array is `T (*p)[N]`, an array of pointers is `T *p[N]`, and deeper
  pointer/array alternations preserve the same precedence instead of moving only
  the nearest parenthesis.  Casts, parameters, locals, members, typedefs, and
  exported type strings all share this speller. The internal postfix builder is
  generic enough to obey the same rule for a function suffix, although current
  `Datatype` traversal supplies pointer and array modifiers only.

  Every declaration places both halves around its name, because the front of a
  pointer-to-array declarator (`T (*`) is not a type on its own.
  `TypeSpeller::type_name`, the declaration-position spelling, therefore returns
  the pair too, with an empty back for everything but a C pointer whose
  declarator needs one. A cast or an exported type string is `<front><back>`
  (`T (*)[N]`); a parameter or a struct member is `<front><name><back>`; a local
  is `<front><name>[ [count]]<back>`, so an array of pointers to arrays keeps its
  count inside the group (`T (*v [2])[N]`); and a return type puts its front
  before the function name and its back after the parameter list
  (`T (* f(int x))[N]`). The rendered-line collapse of §9.3 keys on the back as
  well, so two locals differing only in it both survive.

The invariant that makes the seam free: every `LANG_C` field **is** the constant
it replaces, asserted field-by-field — and by pointer identity for the tokens,
since `printlanguage.rs (parentheses)` decides parenthesization with `ptr::eq`.
Reading the C profile therefore produces the identical token, so introducing the
plane is a byte-identical rewrite and `docs/baseline.json` is never re-pinned.

**(unlace) Language flavours.** A *flavour* is an output-language profile read from a TOML
file (`p9_emit/langflavour.rs`): the file names one of the four languages as its `base` and
overrides parts of that language's `LangProfile`. `printc/ (PrintC::set_flavour)` selects
the base language as `option setlanguage` does and then makes `PrintC::lang` return the
flavour's profile; `PrintC::set_name` drops it, so selecting a language by name always
renders the built-in one. `out_lang` stays the base, so the type speller, the statement
emitters of `langrust.rs` and `langgo.rs`, and every pass that asks `OutLang` what a
construct means behave as they do for the base language. A flavour changes what the printer
writes and nothing about the recovered function. With no flavour, and with a file that sets
only `base`, the output is the base language's byte for byte.
A file may also set `name`: a string with some text in it, which the JSON document reports as
`language_flavour`. `Flavour::name` returns it. Without `name` the CLI takes the file's stem
(`crates/unlace-cli/src/langfile.rs`). The name does not change the printer.

The profile is not the whole of a language. A statement emitter may write a keyword as text,
a pass may test `out_lang` where a capability would do, and a form selects which language's
emitter runs, not a spelling. So a field is overridable only for the base languages whose
printer reads it at **every** site that prints the construct. The loader's tables
(`KEYWORDS`, `OPERATORS`, `FORMS`, `CAPS`) record that per field and base, and
`langflavour.rs (load)` refuses everything else with the field's name: an unknown key, a
value the field does not take, an override the base language's printer cannot honour
(`forms.switch: the c printer cannot honour "rust-match": ...`). Each row was established
twice: by reading the field's readers, and by a corpus check per base language over 22
native fixtures of `crates/unlace-analysis/tests/fixtures`, the Rust and Go fixtures of
`tests/fixtures` and two DEX files. For a keyword or an operator the check sets the key to a
marker and requires that the output equals the base language's except where the marker
stands for the default spelling, and that no default spelling of the construct is left
outside comments and constants. A key that leaves one behind is not offered for that base.

- **Keywords** are the profile's `kw_*` fields and `null_literal`. C and Java take all
  fourteen keys (`break`, `case`, `continue`, `default`, `do`, `else`, `for`, `goto`, `if`,
  `null`, `return`, `switch`, `true`, `while`); `true` is printed only as the condition of
  an endless loop. Rust takes `break`, `continue`, `default` (its `_` arm), `else`, `if`,
  `null`, `return`, `switch` (its `match`) and `while`. Go takes `continue`, `else`, `goto`,
  `null` and `switch`: its statement emitters and conversion closures write `if`, `return`,
  `break`, `for`, `case` and `default` as text.
- **Operators.** An `OpToken` is a static compared by identity (`printlanguage.rs
  (parentheses)`), so a flavour does not replace tokens. It carries a spelling per token,
  and every place that writes a token's opening text asks `printc/ (PrintC::op_spelling)`:
  the RPN emitter, and the statement emitters that write `!`, `&&`, `||` or `=` themselves.
  Precedence, associativity, spacing and parenthesization stay the token's. A key covers the
  C token and the token the base language's `map_token` puts in its place; where the base
  prints two keys as one token (Go's `>>` for both right shifts) a file may set one of them.
  Rust does not take `plus`, `minus` or `multiply` (integer arithmetic prints as
  `wrapping_*` calls) nor `assign` (an array initialization writes its `=` as text). Go
  does not take `boolean_not`, `boolean_or`, `not_equal`, `boolean_xor` or `assign`, which
  its bottom-test loop header and its conversion closures write as text. The compound
  assignments, `++`, the conditional, the unary minus, address-of, dereference, the member
  and subscript tokens, the cast, the call, the comma and the or of enum constants have no
  key.
- **Forms.** A form picks which language's emitter prints a construct. That emitter writes
  its own language's keywords and expects the structure its language was given, so most
  forms cannot be mixed. Three can. C takes `member = "rust-deref-paren"`: `p->f` prints as
  `(*p).f` at every member access, the constant-pool reference of `printc/cpoolprint.rs`
  included. Rust takes `goto = "c-goto"` (with `keywords.goto`, which Rust lacks) and
  `label = "c-colon"`: the jump Rust renders as a diverging marker prints as a `goto`
  statement and its target as a label line, so no marker is counted.
- **Capabilities.** C takes `implicit_bool_conditions = false`, which is `truthycond off`:
  the capability is read at the one site that option acts on. No other capability is
  overridable. Ten are read by nothing. `c_for`, `integer_promotion` and
  `signed_text_byte` describe the base language to the passes, which ask `OutLang`, and to
  the arithmetic of case labels. The rest are read at some of the sites that print the
  construct and not at others: `brace_elision` leaves the one-line `if (c) break;`,
  `integer_suffixes` the suffix of a pointer scale, `ternary` the guarded ARM shift and
  `paren_conditions` the `while( true )` of an endless loop.
- **Types.** There is no type table. The speller is chosen by `out_lang` (`langtypes.rs`),
  not read from the profile, and a type's name is also its identity in the type factory.

The one text pass after the printer, the cookie literal-return rewrite of
`crates/unlace-decomp/src/infra/decompile_drive.rs`, matches and writes the printer's
spellings of `=` and `return`, so it also applies under a flavour that respells them.
Identifiers are still checked against the base language's reserved words
(`LangProfile::sanitize_identifiers`).

Three surfaces load a flavour. `--language-file FILE` on `decompile` and `decompile-all`
(`crates/unlace-cli/src/langfile.rs`) reads and checks the file while the command line is
parsed, selects its base language as `--language` would, so every reader of the options sees
the base, and installs the flavour once the options are applied; `--language` and a
`setlanguage` for another language are refused with it, and a `--jobs` worker reads the file
again. The console command `language file <path>` does the same in a script. The facade's is
`Decompiler::with_language_file` in `crates/unlace/src/unstable/flavour.rs`.
`decompile-project` and `decompile-graph` refuse the flag: their output is C by contract.

**(unlace) The rust-language back-end.** `option setlanguage rust-language` selects
it (`p0_knowledge/options.rs (OptionSetLanguage)`, the upstream selector, which
now rejects a name no back-end claims rather than silently keeping C). The
recovered function is not re-analysed: the same `Funcdata`, the same types, the
same structured block tree render through a different profile. Three files carry
it: `p9_emit/langrust.rs` (the profile, the capability record, the three
`OpToken`s whose spelling or precedence differs, and the emitters for the shapes
that are not C's), `p9_emit/rusttypes.rs` (the speller), and the
`LangForms` matches in `printc/` that choose between them.

What differs, and why each is a language fact rather than a preference:

- **Signature** `unsafe fn n(mut a0: T) -> R`. `unsafe` because a decompiled body
  dereferences raw pointers, and an `unsafe fn`'s body carries them with no inner
  block; `mut` on every parameter because a decompiled body assigns to its
  parameter slots and the recovery does not distinguish the ones that do. A unit
  return is omitted rather than spelled `-> ()`.
- **Declarations** `let mut n: T;`, with an array count folded *into* the type
  (`[T; N]`) rather than trailing the identifier.
- **Types** `i8`..`i128` / `u8`..`u128` / `f32` / `f64` / `bool` / `*mut T` /
  `[T; N]` / `()`. A recovered text byte spells `u8`, never `char` — a Rust `char`
  is a 4-byte Unicode scalar with a validity invariant that a decompiled byte does
  not carry. A declared `signed char` (chapter 01) is not the target's text type
  and spells `i8`, so `c as i64` sign-extends; its byte constants print as
  numbers, since `b'a'` is a `u8`. A width Rust cannot name (3/5/6/7, x87's 10) spells `[u8; N]`, which
  is *more* faithful than C's `undefined3`: it names the storage exactly and does
  not claim to be a scalar.
- **Integer widening** remains explicit: Rust has no implicit C integer
  promotions, even when a wider arithmetic operation consumes the result.
  `p9_emit/rustextend.rs` interprets signed core text storage at its
  signed integer width before `INT_SEXT` widens it. A byte stored as `u8`
  therefore extends through `as i8`, preserving negative byte values without
  changing text declarations, pointer pointees, or return signatures. Narrow
  arithmetic stays inside that interpretation so its original truncation occurs
  before widening. Zero extension retains unsigned interpretation.
- **Recovered composite names** are spelled in *type* position rather than
  flattened to an identifier. A composite carries whatever spelling the debug
  info recorded — `Result<u8, u32>`, `Vec<u8, alloc::alloc::Global>`,
  `(u8, u32)` — and every character in those is legal Rust type syntax, so the
  identifier sanitiser would turn `Result<u8, u32>` into `Result_u8__u32_` and
  discard the one thing the reader wanted. What falls outside the type grammar
  (a DWARF `{closure#0}`, a codegen-unit suffix) still collapses to `_`, and a
  name whose brackets do not balance falls back to the identifier sanitiser
  whole, because a stray `<` would swallow the rest of the declaration.
- **Names** are rendered as Rust *paths*, not flattened into identifiers. `::` is
  legal wherever a name is used — a call, a static — because that position takes a
  path; only a `fn` *definition* needs a bare identifier, so it takes the last
  component and the full path goes in a comment directly above. Flattening `::` to
  `__` everywhere (what a naive identifier sanitiser does) discards the module
  structure for nothing and produces `alloc__vec__Vec__resize` where
  `alloc::vec::Vec::resize` is both valid and what a reader expects.
- **Operator precedence** comes from a declared ladder, not from per-token
  numbers: `LangProfile`'s `PrecLadder` names each tier once, in order, with its
  rank. A language remaps only the tokens whose tier it MOVES — everything else
  keeps the ported C table's number — so the ladder must speak the same numbers
  the table does, and a test asserts that any tier a language leaves in place
  keeps C's rank exactly. Rust moves four: `& ^ |` sit ABOVE the comparisons where
  C puts them below, every comparison shares one non-associative tier where C
  ranks relational above equality, and `as` gets a tier of its own between the
  multiplicative and unary operators. The first of those is why the ladder is
  declared rather than hand-numbered — it changes what `a | b == c` *means*, so
  getting it wrong is a silent wrong answer rather than a syntax error, and
  hand-numbering eleven tokens is precisely how that happened once already.
- **Casts** `x as T`, which inverts the operand order relative to C's `(T)x`;
  every cast site brackets its operand with `push_cast_open`/`push_cast_close`
  instead of emitting the type inline. The `as` token additionally sets
  `OpToken::paren_before_angle`, because `x as i32 < 5` parses `i32 <` as the
  start of generic arguments and precedence alone cannot express that.
- **Loops** `loop { }` for the infinite form, `while c { }` with no parenthesised
  condition, and `loop { body; if !(c) { break; } }` for the bottom-tested one.
  A condition carrying statements — what C renders as a comma expression — becomes
  Rust's block expression `while { stmt; c } { }`. The C `for` header is not
  reached at all: `analyze_for_loops` is gated on `LangCaps::c_for` at the
  `ArchContext` copy, because the reroll physically MOVES the initializer and
  increment and rendering that as a `while` would drop them, while moving them
  back at print time would let a `continue` skip the increment.
- **Multi-way branches** `match v { A | B => { … } _ => {} }`. Arms do not fall
  out, so C's explicit `break;` is dropped; a `match` on an integer must be
  exhaustive, so a `_` arm is synthesised when the recovered switch had no
  `default`; and a wildcard must come last, so the default arm is hoisted (safe,
  because the remaining patterns are disjoint integer literals). Multi-label arms
  are free — `emit_switch_case` already enumerates one `case N:` per jump-table
  index for a shared block, and the same list joins with ` | `. Each pattern is
  the label C prints, signed to the scrutinee's type and masked to its width,
  since rustc rejects a pattern outside that type's range. Note the ordinary
  `case A: case B: body` shape is ONE recovered case with two indices, not a
  fall-through chain.
- **Selection expressions** the `iteregion` recovery renders `dest = if c { A }
  else { B };`. Rust's `if`/`else` is an expression, so this is a *better* form
  than C's `?:`, not a lost one — the passes stay on.
- **Returned Rust Option condition.** `p9_emit/rustoption.rs` uses the
  locked direct-call output prototype and imported `VariantLayout` for a
  complete AMD64 Rust `Option<u64>` scalar pair in RDX:RAX. It requires the
  eight-byte tag at offset zero and the payload at offset eight, along with
  distinct, recorded `None` and `Some` discriminants of zero and one. In a
  simple structured if, an equality test of the exact low return word becomes
  `if let ::core::option::Option::Some(_) = callee(...)` or the corresponding
  `None` pattern. Branch polarity and implied Boolean negation determine the
  pattern. The call and each intermediate must have just their one expected
  reader. The constructor path is absolute, and the whole call is evaluated
  in the same condition with the original branch bodies. Explicit prototypes
  retain priority. Unresolved or indirect calls, different layouts, narrowed
  or shared results, and absent DWARF keep the ordinary condition rendering.
- **Named reference Option condition.** The independent
  `p9_emit/printc/rustoption_niche.rs` path corrects the null test of a named
  AMD64 Rust `core::option::Option<&u64>` input. The imported `VariantLayout`
  must describe an eight-byte union, an eight-byte discriminator at offset
  zero, a fieldless `None` selected by zero, and the default `Some` containing
  exactly one eight-byte pointer to an unsigned eight-byte integer at offset
  zero. The complete declared input, mapped symbol and payload types must
  agree with exactly one live prototype parameter at the same physical
  address and width. Relative pointers and hidden or indirect parameter
  storage are refused. The union scorer's read-facing choice of `Some` is
  not an owner type.
  A nonvolatile, nonpersistent input with one high-variable instance and one
  reader can become `if let ::core::option::Option::Some(_) = value`, or the
  qualified `None` pattern. The final equality/inequality, bounded implied
  Boolean negation chain and branch polarity select the pattern; each
  intermediate has only its expected reader. The emitted owner name follows
  ordinary explicit renames. Keyword names and names the current Rust
  variable-token path would sanitize are refused. The rule changes
  only the condition spelling and retains both branch bodies. It does not
  infer an Option from a pointer or integer. Explicit parameter types remain
  authoritative; absent metadata, other languages, aliased or partial names,
  shared inputs, consumed payloads, saved conditions and other layouts keep
  their existing rendering. Single-word returned Options and construction of
  Option values remain separate from this named-input path and from the
  tagged scalar-pair rule above.
- **Literals** no `U`/`L`/`LL` suffixes (Rust infers the literal type, and naming
  a width here would assert one this site does not know); `b'a'` for a 1-byte
  character constant with a printable spelling and the integer otherwise, since
  Rust has no `'\xff'`; and a string body escaped with Rust's set, which has no
  `\a`/`\b`/`\v`/`\f` and in which a single quote must be BARE — `"PCRE\'s"`
  does not tokenize.
- **Three unlace rendering defaults are suppressed by capability, not by asking an
  operator to flip them**: `truthycond` (DIV-37) would emit `if x` on a `u32`,
  `braceelide` (DIV-38) would emit a braceless body, and `nullprinting` (DIV-35)
  would emit `NULL` (Rust spells it `core::ptr::null_mut()`). `condfold`'s comma
  operand has no Rust form either and is refused the same way.
- **Constructed null expressions** use `printlanguage.rs (TagType)`'s
  `LiteralToken`. `printc/ (PrintC::emit_atom)` emits that final Rust spelling
  through the same variable-markup path, preserving the operation and varnode
  associations while keeping the parentheses in `core::ptr::null_mut()`.
  Recovered variable names, including enum constants, still pass through the
  identifier speller. The tag preserves this distinction for both constant
  and variable highlighting. C and Go null atoms keep their existing tags.
- **What Rust cannot express** is marked, never silently emitted. The structurer
  manufactures `goto`s as its escape hatch, and Rust has no `goto`. A goto whose
  target starts later in the same statement list or in an enclosing one prints as
  `break` out of a labeled block, and one whose target starts earlier as
  `continue` of a labeled loop (*Gotos as labeled blocks* below). Any other goto,
  one into an `if` arm, a loop body or a `match` arm that does not hold it,
  renders as a comment plus a **diverging**
  `panic!("unlace: unstructured goto to <label>")`. Diverging so the document still
  type-checks in any position, loud so a reader cannot mistake it for a
  translation, and greppable because that count over a whole-binary render IS the
  quality number for this back-end — exactly what `gotoreduce`,
  `ifelseflatten` and `crossjumprevert` reduce. A genuine switch fall-through gets
  the same treatment: resolving it needs the next arm's body duplicated, which is
  a block-graph edit and not a printing decision.

**Gotos as labeled blocks (`rustgotoblocks`).** Before a Rust body prints,
`p9_emit/rustgotoblocks.rs (plan)` places a labeled region for each goto it can
lower. A region sits between statements, so the plan works on the statements a
list prints in order: a top list (an `Ls` or `Graph` that is not an item of
another list) with the `Ls` items it prints inline taken apart. A goto's target
starts where its front leaf starts. The plan resolves each goto in the lowest
such sequence that holds the goto and a statement starting with the target:

- the goto is in an earlier statement: a labeled block opens before the first
  statement holding a goto to that target and closes before the target's
  statement, and each goto prints `break 'label_<addr>;`:

  ```rust
  'label_19d0b: {
    ...
    if a1 != core::ptr::null_mut() {
      v2 = (*a1).field_0x8;
      ...
      if v1 & 1 != 0 {
        break 'label_19d0b;
      }
    }
    v2 = 0;
    ...
  }
// label_19d0b:
  (*a0).field_0x0 = v2;
  ```

- the goto is in the target's statement or a later one: `'label_<addr>: loop {`
  opens before the target's statement, the loop ends after the last statement
  holding such a goto with `break 'label_<addr>;`, and each goto prints
  `continue 'label_<addr>;`;
- no sequence holds both (a goto into an `if` arm, a loop body or a `match` arm
  from outside it): the goto keeps the marker.

The regions of one sequence must nest. A block whose start falls inside another
region starts earlier, around it; a loop whose end falls inside another region
ends later, around it. A block that crosses a loop it cannot contain drops the
loop, and that loop's gotos keep the marker. An unlabeled `break` or `continue`
inside a labeled block does not compile (E0695), and inside a region's `loop` it
would belong to that loop, so the loop it leaves prints a label of its own,
`'loop_<addr>:`, and the jump names it. A `break` with no loop around it (a C
`switch` exit, which a `match` cannot express either) would be captured by a
region's `loop`, so that region is dropped. No region holds a `try` whose
`catch` stays open to the end of the body (`itaniumeh`): the region would close
inside the `catch`.

`printc/gotoregions.rs (PrintC::begin_goto_flat)` starts the sequence when a top
list prints all of its items one for one, and
`printc/gotoregions.rs (PrintC::emit_list_entry)` closes and opens the regions
before each statement. An inline `Ls` prints its items in place only when it
would print them one for one anyway: one that prints a `try`, or whose statement
the syntax tree rewrote, prints whole, and the regions that open or close inside
it are dropped. A goto prints as a jump only when the printer finds a region for
its target open around it, so a region that does not print leaves its gotos
marked rather than wrong. Only a language whose goto form is `Unrepresentable`
(Rust) builds a plan; C, Go and Java print exactly as before.
`unstructured_gotos` (below) still counts the markers, so it counts the gotos
with neither form.

The contract is **`syn::parse_file` validity, not `rustc` compilation**, and
`unlace-console/tests/verify_outlang_rust_syntax.rs` enforces exactly that by
parsing the emitted document. Decompiled output calls functions that have no
definition, `CARRY4(a, b)` has no Rust spelling, and `[u8; 3]` does not do
arithmetic; making the output compile is a separate and much larger project.

**The marker is reported, not only emitted** (GH-668). A body whose jump became a
`panic!` is a translation up to that jump and not past it, so a consumer that
reads only the exit code, stderr and the `error` field used to be told a lossy
render was a clean one. Two channels carry the fact now. Every surface that
renders a function names it on stderr in one line — the count, the function, and
the two ways out (`--language c`, which spells the jump as a real `goto`, or a
P8 structuring option that removes it) — and every per-function JSON record
carries `unstructured_gotos`, which is `0` on a C render and on a Rust one with
nothing lost. The **verdict does not move**: exit stays `0` and `error` stays
`null`, because the rest of the body is usable output and a caller that already
treats success as "there is code here" is not wrong.

Both channels count occurrences of `UNSTRUCTURED_GOTO_MARKER` in the *rendered
text*, exported from `p9_emit/langrust.rs` beside the printer that builds
the marker from it. Counting the text rather than the emitter is what makes one
mechanism serve every surface: `unlace decompile` drives `decomp_dbg` as a
subprocess and would never see an in-engine counter, a `--jobs` worker ships
framed records across a pipe, and the WASM front-end holds only the document —
but all of them hold `code`. The matched text includes the marker's unescaped
`"`, which a Rust string literal in the decompiled program can never contain
(the printer escapes an interior quote), so program data cannot inflate the
count. The switch fall-through marker is a comment with no diverging call and is
deliberately outside this count: it is a different lossy construct, and naming
one number `unstructured_gotos` that meant two things would be worse than
reporting the one.

**A function's warnings are recorded as the printer writes them.** Each
per-function JSON record carries `warnings`, taken from the engine's warning
store rather than read back out of `code`. `p9_emit/functionwarnings.rs`
holds one record per warning a render wrote: the address the engine indexed
it at, its stored text, and the line of the render holding its comment. The printer records one wherever it writes a
warning: `printc/ (PrintC::emit_comment_func_header)` for a `warningheader`
comment, at the function's entry; `printc/ (PrintC::emit_comment_group)` for a
comment whose type is exactly `WARNING`, the type `Funcdata::warning` stamps, at
the instruction it was indexed at; `printc/ (PrintC::flush_eol_warnings)`,
which gives every warning collected under `warnstyle inline` the line it
appends them to, so the warnings joined into one `// a, b` comment keep an
address each; and the shell a body without structured blocks prints
(`structured blocks unavailable`, or `decompilation failed` on the console's
text surface), which has no address. A comment of any other type never reaches
a record, whatever it spells: an `--assert comment` (its type carries the user
bit), a declaration's storage comment, a DWARF line, the original name a Rust or
Go render keeps above the prototype. Only a plain render records; a markup pass
over the same function keeps the plain render's records, and
`printc/ (PrintC::take_warnings)` rebases their lines onto the trimmed `code`
as `take_pointer_arguments` does. The edits made after printing (the cookie
return rewrite, pointer-argument casts, the `--jobs` structure renames) keep
every line where it was, so each record's `line` holds its comment. The
records ride `FuncResult::warnings` across the `--jobs` wire and the result
store, and each address is mapped to the target's address units as
`line_mappings` is. `kind` is the kind of an engine stem the slugs leave whole
(`STEMS`: decode failures, flow truncation, out-of-bounds and unmapped flow,
unrecovered jump tables, declined structuring), else the slug
`printc/ (warning_slug)` gives the text, less its ` xN` count, so a slug added
there is a kind at once; else a unlace warning's producer tag, else `other`.
`message` is the stored text less its `WARNING: ` marker. Both warning styles
give the same records but for `line`. The verdict does not move here either;
`error` stays reserved for a failed function.

Go integer stores use `p9_emit/gostorevalue.rs` to match the rendered
pointer's pointee type. When both source and destination are signed or unsigned
integers of the same one-, two-, four- or eight-byte width with different
signedness, the value receives an explicit destination conversion. The guard
compares integer metadata without constructing type-name strings. This
preserves its stored bits while satisfying Go's assignment rules, including
field, plain-pointer and indexed destinations. The pointer and value are each
emitted once, with the original expression modifiers. Floating, boolean,
pointer, opaque and width-mismatched values retain their existing handling;
this conversion does not reinterpret their representations. It also does not
change local partial-field assignments, which use a separate emission path.

Two surfaces refuse the language rather than half-honouring it. `unlace-ghidra`
pins its Clang token-markup document to C (`process.rs`), because that document
is consumed by Ghidra's C token model and Rust text in C token slots is a GUI
regression. `unlace decompile-project` errors, because its `.c`/`.h`/`.asm` export
is C-shaped end to end.

**Verified Go pairs.** `p9_emit/gopairreturns.rs` renders the pair-result
metadata imported by `godwarfsig` when that option is on (formerly also gated by
the `gopairreturns` option). With it off, call emission bypasses the pair adapter
and projection dispatch before inspecting any call contract.
Every consumer verifies the full two-field, 16-byte, eight-aligned integer
layout against its language facet; a name prefix or an ordinary two-field
record is insufficient. `SpellCtx` shares the enabled architecture's type
factory without copying its metadata table. Function declarations and function
pointer types use the same `(int64, uint64)`-style result spelling. Local
storage remains an anonymous struct with named result fields.

A statement call assigns both fields from one invocation. An implied call
passes its two results as the sole arguments of a function literal returning
the struct; the original call evaluates outside that literal's parameter
scope, so generated parameter names cannot capture caller identifiers. Returns
project a stable local's two fields, forward a matching pair call directly,
or use the inverse function literal to evaluate any other joined expression
once. PIECE constructs the struct from its low and high eight-byte operands,
with explicit scalar conversions where required. A verified pair cast of an
implied eight-to-sixteen-byte zero extension constructs the low field and a
zero high field, including a wholly zero pair. A 16-byte left shift by exactly
64 bits instead constructs a zero low field and takes the input's low word.
Go reads that word from validated pair storage or a materialized 16-byte local;
it does not apply an integer shift to a byte array. The selected input is
read once. Other shift amounts, volatile values and unproven storage retain
the ordinary emission path. An opaque 16-byte integer or byte carrier from a
call, load or materialized local may also feed a proven pair. Go passes that
carrier once into a function literal that reads its two words; C uses a
compound union value with the proven pair layout. A call may have an opaque
16-byte return type, or an unlocked unresolved prototype with an existing
16-byte result varnode. The latter retains the recovered result width even
when the provisional prototype still says void. A locked void return or an
already typed pair does not qualify for this conversion.
These adapters avoid an invalid direct conversion between a byte array or
128-bit integer and the pair struct. Existing field extraction
and partial stores retain their ordinary struct semantics. An eight-byte
SUBPIECE at offset zero or eight projects the corresponding validated field,
including from an implied indirect call, and converts signedness at the scalar
field rather than casting the whole struct to an integer. Conversion between
two verified full-width pair layouts with different signedness passes the
source once to a function literal. The literal converts each field to the
target's integer type in order, preserving both physical words through
returns and assignments. This conversion requires the existing pair facets
on both types and a complete nonvolatile value.
If call-output extraction instead narrows a field to fewer than eight bytes, the shared
integer field renderer preserves that width, including a narrowed second
result from a callback, without evaluating the call twice. If call-output
trimming has already reduced an amd64 ABIInternal call to one eight-byte
register, an exact RAX/RBX storage match selects the first/second result from
the single-evaluation adapter. C and Rust make the same projection directly
from the ordinary struct-valued call while both import options are enabled.
A callee's two-result type alone does not turn
that narrowed output back into a whole struct. Operation and
variable associations remain attached to the recovered expressions. C and
Rust continue to render the ordinary proven struct; with either import option
off, their previous output is unchanged.

**Go output (`outlang go`).** `p9_emit/langgo.rs` adds a Go profile and type
speller to the shared RPN and block printer. `outlang c|rust|go` is a cataloged
alias of `setlanguage`; the engine default is C and the CLI automatic policy is
unchanged. Explicit Go selection applies to any input language. Function names
are legal Go identifiers with the original qualified symbol in a comment;
invalid names, keywords, predeclared names and the generated helpers' `math`/`unsafe`
package names use an injective byte-hex escape, including escaping
the escape prefix itself. Locals, parameters and member tokens use the same rule.
Same-package call references omit that package qualifier. For Go source images,
`p9_emit/gopackage.rs` also resolves the current function's package for
record type spelling: `main.scale` uses `*point` for `main.point`. The context
reaches nested pointers, arrays, local declarations and conversions. Import-path
dots, method receivers and generic function arguments do not alter the package
boundary. Only a simple type identifier with the exact package prefix is
shortened; external and compound type names retain their existing spelling.
This per-document context never renames the interned type and is cleared for
other source or output languages.

A proved pointer receiver uses the first imported parameter as the Go
receiver, keeping its original name, type and RAX storage. The remaining
formal and result keep their original ABI positions. A same-package direct
call with that exact target, matching prototype, and both full-width
operands uses the Go method expression `(*T).Method(receiver, argument)`.
If an emitted parameter or local shadows `T` and the first operand's
declaration proves it is a pointer to that exact named type, the call uses
`receiver.Method(argument)` with the original receiver evaluated once.
An explicit name or prototype, a different target, or a call-site override
keeps the ordinary declaration or call renderer. C and Rust use the same
physical prototype and operand rendering as before.

Go integer and float names retain the recovered byte width. Unknown or unusual
widths use `[N]byte` storage rather than assert a different integer size. Arrays
use `[N]T`, pointers use `*T`, void/opaque pointers use `unsafe.Pointer`, and a
code pointer with a recovered prototype uses `func(...) T`. Signatures use
`func name(parameter T) R`, with no return type for void, and locals use `var`.
Variadic tails use the blank identifier so they cannot capture a source name.
This is a presentation of the recovered ABI: it does not infer missing Go
multi-results, receivers, strings, slices or interfaces.

Go's floating-point equality is false for unordered operands. In a
short-circuit conjunction whose first clause is a positive IEEE float32 or
float64 equality, the printer can omit a private second clause made solely
of negated NaN tests of those operands. Each tested value must match an
equality operand by SSA identity or identical constant bits. The fold admits
constants, materialized floating-point locals, register inputs, and proven
read-only float inputs. It requires a statement-free second clause and
preserves the first comparison and the enclosing branches. Implied operand
expressions, volatile values, ordered inequality, and guards of other
operands retain their existing condition.

`p9_emit/gopointerarith.rs` preserves the live pointer base of byte
arithmetic emitted as Go. When a pointer result or conversion contains an
integer addition with exactly one declared pointer operand, it emits
`unsafe.Add(unsafe.Pointer(base), offset)` followed by the required pointer
conversion. Both operands and the result must have the architecture's native
four- or eight-byte pointer width. A bounded chain of implied same-width
copies and casts may be removed to expose the addition and its operands.
The base must be a non-implied pointer value and the offset a named integer or constant;
volatile values, globals, annotations, effectful expressions, two-pointer
additions and other widths retain their existing handling. Negative constant
offsets use the signed interpretation of the native word, and named signed
offsets retain their type. No operand is evaluated twice. This avoids losing
Go allocation provenance by converting the pointer through an integer, while
leaving genuinely integer addresses on the existing conversion path.
This does not repair an unsupported artificial pointer member of a byte-array
carrier; that member retains its existing type error even when its surrounding
pointer arithmetic is corrected.
The diagnostic `nocastprinting` setting retains its existing behavior.

Go `PTRADD` can use a zero-offset `PTRSUB` that exposes the first element
of a fixed array. For an implied projection with equal-width byte-addressed
pointers and matching element width, the `unsafe.Add` base is the original
array pointer. Converting the address directly avoids dereferencing the
array and relies on Go's pointer conversion, since an array value has no
implicit pointer conversion. The original scale and enclosing load or store
still determine the byte offset and access. A pointer loaded from memory
remains a load and is evaluated once.

A Go record address at a positive byte offset before its first known field
uses the same `unsafe.Add` form for a named, complete record with a native
pointer base. The address keeps the original pointer and byte offset, and any
surrounding load or conversion still supplies its original width. The rule
does not create a field in padding or apply to a relative base, a direct
dereference already folded into a member expression, or suppressed casts.

`p9_emit/gobyteview.rs` makes bounded artificial members of byte-array
storage usable under Go output. A final unnamed piece covering the whole array
reads or writes the array value directly. A one-, two-, four- or eight-byte
integer piece uses `*(*T)(unsafe.Add(unsafe.Pointer(&path), offset))`, preserving
the named member/subscript prefix and the exact memory offset. This is an lvalue
for stores as well as a read. Its integer type follows the emitted Go value type,
so its signedness agrees with the surrounding assignment and operand conversions;
the facing IR type must independently qualify for the same kind of view.
The varnode and both value types must have the access
width, and the complete access must fit inside an array of one-byte unsigned or
unknown elements. Anonymous partial types of such arrays use their cached
unsigned or unknown stripped type. Negative or overflowing offsets, unsupported
widths, other containers, volatile or annotation values, address-position
accesses and pending casts keep their existing handling. An unknown scalar
carrying floating-point data also declines the integer view. This changes only
Go spelling; it neither changes the ABI nor infers source tuples. In particular,
an inferred two-word result remains `[16]byte`, with both words preserved.

`p9_emit/gobyteextract.rs` prints a scalar `SUBPIECE` of a whole named
local byte array as a bounded typed read. The local's actual declaration and
the Go value type must both identify the complete byte array. The source must
be explicit, nonvolatile and addressable; implied expressions, globals,
annotations and constants keep the existing handling. Integer results of one,
two, four or eight bytes use their read-facing type, or the defining type when
there is no reading operation. A result consumed directly by a store instead
uses the rendered destination pointer's integer pointee type; both that type
and the facing result type must qualify. This preserves the store's signedness
even when inference gives the local pointer and the access different types.
Pointer, boolean and floating results decline,
as do unknown results consumed as floating-point storage. A constant low-end
byte offset must fit completely inside the input. For big-endian storage its
memory offset is `input size - result size - low-end offset`; little-endian
storage uses the low-end offset directly. The read takes the address of the
existing local, so an earlier call that produced the array is neither moved
nor duplicated. This is Go output spelling of the recovered register carrier;
it does not infer a source multi-result signature.

Go integer extensions retain their explicit widening conversion before the
consuming expression. C's implicit-promotion rule cannot hide a `SEXT` or
`ZEXT` in Go. A narrow signed interpretation is kept inside the widening cast,
so scaling a signed byte happens at the recovered wider width rather than
overflowing the byte first.
Widening a boolean uses the Go conversion form that evaluates its operand once
and returns integer one or zero; a boolean is never used directly in arithmetic.

The token table puts shifts and bitwise AND with multiplication, OR and XOR
with addition, and all comparisons below those groups. Boolean XOR is `!=`.
Equal-precedence right nesting retains parentheses unless the same associative
operator permits flattening. Operand and assignment conversions use the type
actually emitted for each local after declaration collapse and signedness
selection, rather than an earlier SSA member's type. Integer constant copies
spell the destination-width bit pattern directly, so an unsigned destination
receives `0xffffffffffffffff` rather than the invalid constant conversion
`uint64(-1)`. The same rule follows at most eight implied, same-width integer
COPY/CAST nodes when a constant reaches a return or operand; it never folds
named values, arithmetic or effects. Numeric conversions use
`T(value)`; integer and pointer conversions carry `uintptr` and `unsafe.Pointer`, and pointer indexing
uses `unsafe.Add` with the IR's byte scale. Boolean-to-integer conversions use a
single-evaluation function literal. Float storage transfers use the matching
`math.Float32bits`/`Float64bits` and inverse operations, preserving the distinction
from numeric conversion. Non-finite and negative-zero literals retain their bits.
For a locked Go return with a complete named record consisting of two adjacent
eight-byte `void *` fields, `p9_emit/gozerorecord.rs` spells an implied
16-byte zero extension of a literal zero as the record's empty composite
literal. The two fields are nil. The check follows only the existing bounded
carrier's copy and cast chain. Live or nonzero carrier words use the usual
rendering, and the underlying return and its storage are unchanged.
Rune and string escaping uses Go syntax; invalid rune values stay numeric. A
resolved one-byte C string pointer uses `unsafe.StringData` and includes its
terminating zero. Wide or truncated pointer strings retain their address.
Internal one-byte `DISPLAY_STRING` values use the same data-pointer conversion
and retain their recovered pointer type before any caller conversion. This
also covers length-bounded Go string arguments rewritten by `fatstr`; their
separate length operand is unchanged. A Go string value cannot be converted
directly to `unsafe.Pointer`.

On AMD64 Go ELF with `godwarfsig`, a guarded one-byte load may render as
`unsafe.String(data, length)[index]`
(`crates/unlace-emit/src/p9_emit/gostringindex.rs`).
The effective locked definition must still carry the single verified
Go string formal. Explicit local prototypes or parameter maps withhold
the rewrite even if their physical words look identical. The leaf must
branch on a full-width unsigned comparison of the original index and length.
Only the passing exit may load through the original data input and that
same index at unit stride. Its sibling returns a byte input and never
constructs the string. Unmatched layouts, observable pointer uses,
independent pointer and count inputs, and unguarded loads keep the raw
expression. C and Rust use the raw expression. The definition, public
prototype, and all calls still use the two original ABI words.

Go has neither ternary nor comma expressions. Recovered if diamonds remain
statements. A short-circuit operand with leading statements evaluates those
inside a `func() bool { ...; return condition }()` operand, so skipped operands
have no effects. While and C-shaped for loops become Go `for` forms. A bottom-
tested loop uses a fresh first-iteration boolean in its for header: the first
condition is skipped, every later condition is tested, including after continue.
Braces and else clauses share the required lines regardless of C brace options;
selecting Go does not mutate those options.

Switch labels sharing a body form one comma-separated case. A case's sole goto
to another case can be rendered by ordering those cases adjacently and replacing
that goto with `fallthrough`; its now-unused label is suppressed. The decision
uses the current block graph, not stale chain metadata after return duplication.
Other gotos remain explicit, including jumps Go's lexical scope rules may reject.
Unknown machine helpers retain their operands. The broad contract is parseable
Go; compilation and execution are checked for the supported scalar, pointer,
conversion and control-flow fixtures. Missing types, low-level helpers and
incomplete ABI recovery still prevent arbitrary output from compiling.

**The java-language back-end.** `option setlanguage java-language` selects it;
the CLI selects it automatically for a DEX file (chapter 00). It follows upstream
`PrintJava`, which is `PrintC` with a handful of overrides, so here it is a
profile plus a few `OutLang::Java` arms: `p9_emit/langjava.rs` holds the
profile, the type speller and the Java string escapes, and
`p9_emit/printc/cpoolprint.rs` the operator forms.

- **Spelling.** A logical right shift prints `>>>` and its assignment form
  `>>>=` (`TypeOp::selectJavaOperators`), a null pointer prints `null`, and a
  string escapes as Java does, with `\uXXXX` for anything without a short escape
  (`langjava.rs (print_unicode_java)`).
- **Types.** A Java reference is a pointer in the type system, so the speller
  (`langjava.rs (JavaSpeller)`) strips pointer levels: a pointer to a class
  structure is the class name, and a pointer to a primitive or to another
  reference is one array dimension (`langjava.rs (is_array_type)`, upstream
  `PrintJava::isArrayType`). Core types print as `byte`, `short`, `int`, `long`,
  `char`, `boolean`, `float`, `double`.
- **Capabilities.** Java has no comma operator, no integer-as-condition test and
  no `U`/`L` literal suffixes, so the capability record turns those renderings
  off. `goto` stays, as in upstream's output.
- **Members and calls.** A member reached through an object reference prints
  with `.`; `instanceof` is a binary operator. A call through a method reference
  prints `object.method(args)`, the object being the call's `this` argument,
  which the argument list then omits (`cpoolprint.rs (java_callind_ir)`,
  upstream `PrintJava::opCallind` and `getHiddenThisSlot`). A LOAD or STORE
  through a reference prints the referenced value, with `[0]` only for an
  array reference that is not itself a field, an index or a pool reference
  (`PrintJava::needZeroArray`).
- **Allocation** (unlace, `option javanew`, default on). Dalvik allocates an
  object with `new-instance` and initializes it with a separate `invoke-direct`
  of `<init>`, and upstream's Java output keeps both statements:
  `v = new(T); v.<init>(args);`. `p9_emit/javanew.rs (pairs)` finds each
  `<init>` call whose object comes from a NEW earlier in the same basic block
  and reaches nothing in between but the call's own method reference; the NEW
  statement is then dropped and the call prints `v = new T(args)`
  (`cpoolprint.rs (java_callind_ir)`). The arguments keep their own
  statements and order, which is sound because Java evaluates them after the
  allocation too. A pair split across blocks — an `if` choosing between two
  constructors — keeps the two-statement form.
- **Constructors** (unlace, `option javanew`). A constructor (`<init>`, with or
  without its overload suffix) is declared by its class name, the part after
  the last `$`, with no return type. In a constructor, an `<init>` call on the
  method's own `this` input is Java's `this(args)` when the called method
  belongs to the same class and `super(args)` otherwise
  (`javanew.rs (ctor_calls)`, the class read from the DEX model). The
  no-argument `super()` to `java.lang.Object` is the call Java inserts
  implicitly, so it prints nothing.
- **Exceptions** (unlace, `option javatry`, default on). Dalvik's `throw` lifts to
  `throwException(x)` followed by a RETURN; the RETURN is a halt (chapter 2),
  and the pair prints `throw x;`. A `java_try` dispatch (chapter 2) prints as a
  `try` statement (`printc/javatryprint.rs`). The dispatch structures as an
  `if` one of whose arms starts at the handler: the arm is the catch clause,
  and the protected statements are the `if`'s other arm or, when the handler
  ends the path, the statements that follow the `if` in its list (nested lists
  flattened). The protected part runs to the last statement inside the
  handler's ranges; a statement between two of them that cannot throw is
  inside too (D8 leaves those out of a range), and a basic block that straddles
  the end prints its statements on each side by the address of the
  instructions each one executes (`javatryprint.rs (statement_in_range)`).
  What follows prints after the `try` when no clause can fall into it; when one
  can, a tail that cannot throw moves inside, and a tail that can moves inside
  under a comment saying an exception there would not reach the catch.
  Consecutive dispatches with the same ranges are the clauses of one `try`; an
  `if` whose handler arm is the code after it is an empty catch, and an
  `if (dispatch) goto L` is a catch whose body is that jump. The clause binds
  the variable `java_caught` defines (declared only there) and names the types
  its handler catches, `A | B` for several.
- **synchronized and finally** (unlace, `option javasync`, default off; the
  idioms are read in chapter 2, `javasync.rs (idioms)`). A `try` whose
  one clause is a monitor release prints as `synchronized (x) { }`, `x` the
  operand of the `monitorEnter`, with no catch clause. The `monitorEnter` ends
  the list element just before the `try` and prints first, so before a
  statement list prints, `javasyncprint.rs (java_prepare_synchronized)`
  finds each such `try` in it whose preceding element holds the
  `monitorEnter` op and leaves that op out; a marked `try` that then prints as
  a plain `try` (its protected part runs past the ranges) prints the
  `monitorEnter` just before `try`. A `try` whose last clause is a finally
  handler prints that clause as `finally { }`; the earlier clauses print as
  catches. Once the form is chosen (`javasyncprint.rs (java_try_form)`),
  every statement whose op lies on an instruction the idiom stands for is left
  out of the whole function (`java_hide_form`): the monitor operations, or the
  rethrow and the copies of the finally code on the normal paths. A typed
  catch keeps its own copy of the finally code.
- **Signature.** The method name prints without its class path, the `this`
  parameter is hidden, and an empty parameter list prints `()`.
- **Casts.** `CastStrategyJava` decides casts (`cast.rs (java_cast_standard)`):
  a cast between two references is never printed, since Java code converts one
  only through an explicit `check-cast`.

**Constant-pool operators.** In every language a CPOOLREF prints from its pool
record (`cpoolprint.rs (op_cpoolref_ir)`, upstream `opCpoolRefOp`): a string
as its literal (truncated after 2048 bytes), a class as its name, a method or
field as its name, qualified by the object it is reached through, or by its class
when static. `NEW` prints `new T[n]` for an array allocation and `new(T)` for an
object (`cpoolprint.rs (op_new_ir)`, upstream `opNewOp`); the constructor
call follows as its own statement, as in upstream's output, unless Java's
`javanew` folds the two.

## 9.7 Whole-program document renders (`unlace decompile-project`, `unlace decompile-graph`)

**(unlace) Three additive render surfaces** back the `unlace decompile-project`
project export (the CLI driver is
`crates/unlace-cli/src/decompile_project.rs`; usage in
`CLAUDE.md`). All three are pure *readers* of finished state — they run
after analysis, insert no ops, flip no options, and change no byte of any
existing render path (the datatest / stages / `decompile-all --json` outputs
are untouched), which is why none carries a `phases.toml` row or a DIV entry.
That still holds under `--stream`, one level down: the streamed export
drives these same renders and changes no byte any of them produces, but the
project folder it assembles from them has a layout of its own — the single
documented exception, described at the end of this section.

After writing the artifacts, a serial project export reports every rejected
assertion on stderr. Ordinary rejections leave the export successful unless
`--assert-strict` requests a nonzero exit. A directive accepted and later refused
by the pipeline always makes the export fail. These checks include declarations
for callees outside the selected bodies and unresolved local directives; accepted
directives keep their final applied outcomes.

**Type definitions — the `docTypeDefinitions` port.** `printc/
(PrintC::doc_type_definitions)` is the previously-unported C++
`PrintC::docTypeDefinitions` surface — the console `print C types` command
(`crates/unlace-console/src/ifacedecomp.rs (IfcPrintCTypes)`) was a
stub and now wires through it, via the driver
`crates/unlace-decomp/src/infra/decompile_drive.rs (print_c_types)`.
It emits a C definition for every user-defined data-type in the factory,
consuming `crates/unlace-middle/src/substrate/dtype.rs
(TypeFactoryImpl::dependent_order)` (chapter [05](05-types.md) §5.1) so every
definition precedes its uses. Core types, unnamed types, and the internal
`Partial*` slices are skipped; what renders is typedefs, structs, unions, and
enums (`printc/ (render_type_definitions)`; the per-type body renderers —
`compose_type_body`, `compose_enum_body`, `compose_typedef_line` — are pure
functions for unit-testability, and emission is direct string building, since
no emitter markup exists for type definitions). The structures `structsynth`
minted are moved after every other type, in ascending `N`
(`crates/unlace-bandb-core/src/p5_types/structsynth/ledger.rs
(in_name_order)`), because the tree orders them by the address of a field's type
and the header would otherwise change from run to run (chapter
[05](05-types.md), struct synthesis). Two documented `(unlace)`
divergences from the upstream emission, both in service of "the `.h` always
compiles":

- **Forward-declaration block first.** Upstream prints one anonymous
  `typedef struct {…} name;` per type — a form that cannot express a
  self-referential or mutually recursive pointer field. unlace instead emits a
  `typedef struct <n> <n>;` tag+typedef forward declaration for every
  struct/union up front, then the bodies as plain `struct <n> { … };` in
  dependency order; an incomplete (field-less) struct emits the forward
  declaration, annotated `/* opaque */`, and no members. When it still carries
  a width above 1 (a `libctypes` shell, chapter [01](01-program-prep.md)) and
  no complete definition of the name is printed, a storage-only body follows,
  `struct <n> { unsigned char _opaque[N]; } __attribute__((aligned(A)));`
  (`printc/ (compose_opaque_storage_body)`), so a local of that type has a size
  (`re_pattern_buffer preg;` failed with "storage size of 'preg' isn't known").
  A width of 0 (a DWARF forward declaration) or 1 (`DIR`'s placeholder) is no
  width, and those keep the forward declaration alone.
- **Explicit padding fields.** Struct field-offset gaps and trailing padding
  (the field extents vs `get_size()`) render as `undefined1 _pad<hexoff>[N];`
  members, so `sizeof(struct <n>)` under a recompile matches the decompiler's
  layout. Bitfields render best-effort (`<type> <name> : <bits>;`, padding
  suppressed since their byte coverage overlaps the gap computation); unions
  carry no padding.

A non-C identifier is rewritten by `printc/ (sanitize_type_name)` (annotated
`/* renamed from "…" */`). A C keyword (C23 with `<stdbool.h>`: `register`,
`bool`, `typeof`, `alignof`, …) is not one either and gains a `_` suffix: zig's
compiler_rt DWARF names a struct member `register`, and C99 code may name one
`bool`. In C output the printer spells every member and bitfield access through
the same rule, so a renamed member's definition and its uses agree
(`tests/stages/c-keyword-members.toml`). Within a C type definition, member and typedef
declarators use the name written by this rule for their named base type. This
keeps `elm_tag *p`, `elm_tag *list[2]`, and `elm_tag (*table)[3]` tied to the
same declared `elm_tag` alias when DWARF names the type `elm.tag`. The C
declarator still places qualifiers and groups pointer, array, and function
modifiers as usual. Ordinary declarations keep their existing spelling.
A later duplicate name emits a
`/* duplicate type name skipped */` comment instead of a redefinition — the
first definition wins.

**(unlace) A type name and a function name cannot be the same name.** C keeps
typedefs and functions in one namespace at file scope, and POSIX supplies
several spellings that are both: `stat`, `sigaction`, `group` are each a struct
tag and a function. An image that carries `struct stat` in its debug info and
calls `stat()` therefore produced a header where
`int stat(const char *, stat *);` is `error: 'stat' redeclared as a different
kind of symbol` — and, because the parse does not recover, every declaration
after it fails too. `crates/unlace-console/src/project.rs
(build_header)` resolves the clash in favour of the type: a function whose name
is one of the header's typedef names (`project.rs (typedef_names)`) has its
prototype emitted as a comment carrying the full signature, instead of as a
declaration. The type is what every other signature in the file depends on; the
suppressed prototype is one line, and it is still printed. The body still spells
a call to such a function and a cast to such a type with the one name they
share, so for a call target the export does not define, the header declares the
function under another name the linker resolves to the original symbol and
sends the body's calls to it with a function-like macro (`project.rs
(calls_through_label)`): `extern int unlace_fn_stat(char *,stat *)
__asm__("stat");` and `#define stat(...) unlace_fn_stat(__VA_ARGS__)`. A
function-like macro is expanded only before `(`, so `stat *` stays the type and
`stat(file, &buf)` calls `stat`. Before it, every coreutils function that called
`stat` or `sigaction` and carried the struct failed to compile (`expected
expression before 'stat'`); of the 21, 18 now pass their tests. A function the
export defines under a type's name keeps the comment.

**The prototype — one token stream, two documents.** The prototype segment of
§9.2's document walk was extracted verbatim into `printc/
(PrintC::emit_prototype_declaration)` — pure code motion, byte-identical
inside `emit_function_document` — so `printc/ (PrintC::doc_prototype)` can
drive the IDENTICAL token sequence standalone: the same
`set_output_stream()` → emit → `output_str()` capture harness as
`doc_function_full`, plus a trailing `;`, minus the header warning comments.
The contract this buys the export: the `.h` prototype minus its `;` matches
the `.c` definition line **token-for-token** — there is no second prototype
printer to drift. The exporter does not canonicalize the reserved C entry-point
name: a recovered `void main(void)` remains exactly that in both documents rather
than being rewritten to an unsupported `int` signature. Consumers that only need
to syntax-check the header can macro-remap `main` before inclusion. The public driver is `decompile_drive.rs
(print_c_prototype)` (a function with no recovered proto store renders
`void <name>(void);`).

**The recompile prelude.** `decompile_drive.rs (print_c_recompile_prelude)`
generates the typedef block that makes the other two renders compile: one
standard-C typedef per interned *core* scalar type (`typedef unsigned int
uint4;`, …; 8-byte integers always spell `long long` so the text is
data-model independent; `bool` is covered by `#include <stdbool.h>`;
`char`/`void` are real C and emit nothing), then the fixed Ghidra/unlace
`undefined` family — `undefined`, `undefined1..8` (3/5/6/7 mapped to the next
larger unsigned integer, each carrying a sizeof-divergence note),
`undefined16` as `unsigned __int128` where the compiler defines
`__SIZEOF_INT128__` and otherwise a byte-array struct, and `undefined32` as a
byte-array struct. A body computes with a 16-byte value (a function returning
the `rdx:rax` pair ends `return *(unsigned __int128 *)v1;`, `SUB168(x,8)`
reads one), which a struct cannot hold, so with the struct no such body
compiled (tools/semantic `noreturn.checked_div`, `conversions.mul_hi`).

The prelude also gives meaning to the names a body prints that C does not
declare: `alloca(n)` (the stack-allocation builtin) is `__builtin_alloca(n)`,
and `decompile_drive.rs (RECOMPILE_FLOAT_NAMES)` serves both spellings of
`NAN`. The unordered-compare operand test `NAN(x)` (true for a NaN) is the
function-like macro `__builtin_isnan(x)`, and a NaN constant (`NAN`, `-NAN`)
is a `static const float NAN` of the same name, which that macro does not
expand; an infinite constant (`INFINITY`, `-INFINITY`) is `__builtin_inff()`.
`FLOAT_ABS` prints as `ABS(x)`, which the prelude defines with `_Generic` as
`__builtin_fabsf`, `__builtin_fabsl` or `__builtin_fabs` by the operand's type,
so a `float` stays a `float`; `FLOAT_SQRT`, `FLOAT_CEIL`, `FLOAT_FLOOR` and
`FLOAT_ROUND` print as `SQRT(x)`, `CEIL(x)`, `FLOOR(x)` and `ROUND(x)`, defined
the same way over `__builtin_sqrt`, `__builtin_ceil`, `__builtin_floor` and
`__builtin_round`.
`<math.h>`'s object macro `NAN` is undefined first, since it would make
`NAN(x)` a call of a constant, so the constant comes from the prelude rather
than from a later `<math.h>`.
`decompile_drive.rs (recompile_pcode_helpers)` defines the functional forms
the printer falls back to for an op with no C spelling, each named with its
operand sizes (`castctx.rs (func_operator_name)`): `CONCATab(h,l)`,
`SUBab(x,off)`, `ZEXTab(x)`, `SEXTab(x)`, `CARRYa(x,y)`, `SCARRYa(x,y)` and
`SBORROWa(x,y)`, for sizes 1 to 16 (a form with a value of 9 to 16
bytes only where the compiler has `unsigned __int128`). A `CONCAT` name with
two readings among those sizes (`CONCAT115` is 1 over 15 bytes and 11 over 5)
is printed and defined with the widths apart, `CONCAT1_15` and `CONCAT11_5`
(`castctx.rs (concat_name)`); a vector a body builds a byte at a time needs
`CONCAT1_11` to `CONCAT1_15`. Each operand is read
as its bits at its own width: a wider C value (an `undefined3` held in an
`unsigned int`, a sign-extended `char`) gives only its own bytes, and a
`float` or `double` operand (`CONCAT44(v17,v18)` of two float lanes) gives
its encoding, not its value converted to an integer. `UNLACE_BITS` writes its
operand once, into a local of a GNU statement expression: the helpers nest
sixteen deep in such a vector, and an operand written three times per level
grew past what the preprocessor finishes. Without them a body
that prints `return CONCAT31((undefined3)(v >> 8),v <= 1);` did not compile.
`decompile_drive.rs (RECOMPILE_BIT_BUILTINS)` defines the bit and string
helpers the printer names for user ops and p-code ops C has no operator for,
each reading its operand once and at the operand's own width (`sizeof` on the
copy, the bits masked to it, so a negative `int` is 32 bits): `bswap(x)`
reverses the bytes, `ctz(x)` and `LZCOUNT(x)` count trailing and leading zero
bits (the width for zero, as `tzcnt` and `lzcnt` give), `POPCOUNT(x)` the set
bits, `rotl(x, n)` rotates left; `builtin_strncpy` is the compiler's
`strncpy`, and `invalidInstructionException()` (a `ud2`) traps. Undeclared,
gcc torture's `bswap`, `ctz`, `LZCOUNT`, `rotl` and `builtin_strncpy` bodies
failed to compile (`implicit declaration of function`), 103 of them where IDA's
compiled.
An x86 target's prelude includes `<immintrin.h>`, and an AArch64
target's `<arm_neon.h>`, each only on a host of that family, so a fused
vector op's intrinsic (`_mm_mul_ps`, `vaddq_s32`) and its vector types are
declared. `<immintrin.h>` reaches `<stdlib.h>` through `<mm_malloc.h>`,
whose prototypes would collide with the recovered ones of the calls the
header declares, so the prelude defines that header's include guard (GCC's
`_MM_MALLOC_H_INCLUDED`, Clang's `__MM_MALLOC_H`) first. The C library
functions the printer itself spells as calls, with no `CALL` behind them
(`memset` for a zero fill and `memcpy` for a piece copy, the `abs`, `labs`,
`strlen` and `strcpy` builtins), are declared per function:
`callprototypes.rs (printed_library_calls)` finds them in the printed body,
outside literals and comments, and `project.rs` adds each one's
library declaration (`void *memset(void *, int, __SIZE_TYPE__);`) to the
function's call declarations unless one of those already names it. The
header keeps the binary's own declaration of such a name over the library
one (`project.rs (build_header_with_names)`).
`callprototypes.rs (declarations)` declares a called function only when its
prototype is locked, with one exception: a callee the image defines without a
symbol prints under the name unlace made up for it (`sub_11b0`, `FUN_001011b0`),
which no header can declare, so it is declared even unlocked, with the
prototype its calls in the function give it (`call_site_prototype`: one
parameter per argument the first of the calls passing the most passes, at that
argument's type, and the type of the result of the first call that has one,
or `void`), so every call of it in one function declares the same thing. Calls in
two functions can still recover different prototypes; the header then has a
comment for the name instead of an `extern`. A header that also prints that
function's own prototype keeps it instead. Any other named callee nothing locked (an import no table declares,
or a function the export did not decompile) is declared with unknown
parameters, `T name(UNLACE_ANY_ARGS);` (`unprototyped_declaration`), `T`
being the type the call's result has there: its parameters are unknown, and
another call site may pass other arguments. The prelude defines
`UNLACE_ANY_ARGS` (`decompile_drive.rs (RECOMPILE_ANY_ARGS)`) as nothing
before C23, where `T name();` leaves the parameters unspecified (so calls
with different arguments compile) and `(...)` alone is an error, and as `...`
from C23 on (`__STDC_VERSION__ > 201710L`, which also
takes a compiler's `-std=c2x`), where `()` means `(void)`. The
header (`project.rs (build_header_with_names)`) drops such a declaration when
any function declares the name with a prototype, and of several that differ
only in the result keeps a non-`void` one, so a body that reads the result
compiles. Where bodies read the result at two non-`void` types, the first in
sorted order is kept, and a body that reads it at the other type may need a
conversion it does not print.

A function the body names only as a value (`qsort(a, n, 4, sub_11b0)`, a
`PTRSUB(spacebase, entry)` linked to a function Symbol) is no call target, and
no header declares it either (`callprototypes.rs (function_values)`). It is
declared with its Symbol's prototype when that is locked, else with the
prototype of the locked function-pointer parameter it is passed to (qsort's
`int (*)(const void *, const void *)`), so the argument has that parameter's
own type, else as `int name(UNLACE_ANY_ARGS);`, the declaration C gives a
function it has not seen (`function_value_declaration`).

A callee whose result is sixteen bytes (`rdx:rax`, a pair of doubles in `xmm0:xmm1`)
has no C return type the type factory can spell: the recovered result is a byte array,
which a prototype cannot return, so the declaration was dropped and every call of
the callee was an implicit declaration. `callprototypes.rs (wide_return_declaration)`
declares it `undefined16 name(UNLACE_ANY_ARGS);` where the other declarations give up
(`undefined16` is `unsigned __int128` in the prelude, as in the prototype of a function
that returns the value).

An ELF import stub (a `.plt`-family entry the loader named after the import
its GOT slot is bound to, `ConsoleProgram::is_import_stub`) is not defined by
a project export: `project.rs (decompile_pulled)` prints a comment in its
place and gives it no prototype, and the header lists it as not defined in
this project. Its body is only the jump on to the library, so the prototype
recovered from it takes no parameters; as a definition under the import's
name it declared every call to the import as taking none (`too many
arguments to function 'g_set_prgname'; expected 0, have 1`) and would replace
the library function at link time. The calls to it are declared from their
call sites as above.

The non-printer half of
the export (section enumeration, one-instruction disassembly, raw image
bytes, named data symbols for the `.asm`/`README.md` artifacts) lives on the
console engine, `crates/unlace-console/src/engine.rs
(ConsoleProgram::sections, disassemble_at, read_bytes, global_data_symbols)`,
not in this folder.

**The streamed layout.** `unlace decompile-project --stream` (chapter
[00](00-overview.md)) drives these same renders one result at a time and
adds three pieces of its own, none of which a non-stream export can see.
The linear disassembly walk becomes **resumable**
(`crates/unlace-console/src/project_stream.rs (AsmSweep)`): the
same section-by-section walk
`crates/unlace-console/src/project.rs (build_asm)` performs,
cut into steps against a code-byte budget, carrying its scratch state —
above all an in-progress `db` run — across the cut, so a chopped budget
shifts which step a byte is written in and not which byte is written.
`header_lines()` plus every step plus the data tail is the non-stream
`.asm` exactly. The **variables section** (`project_stream.rs
(render_variables_section)`) then carries what the labels lost: a
streamed sweep runs to completion long before any function has
variables, and an append-only file cannot go back under a label, so the
per-function `; arg:` / `; stack:` blocks are collected into one address-then-name
ordered `; --- variables ---` section appended after the sweep, ahead of the unchanged
`; --- data ---` tail (`project_stream.rs (render_data_tail)`). The set of comment
lines is exactly the set removed from under the labels. Finally the
README gains a second **layout** and an in-progress render
(`crates/unlace-console/src/project.rs (render_readme,
ReadmeLayout, render_readme_streaming)`), the first describing the
streamed `.c`/`.asm`, the feed form of `index.jsonl` and `.streaming`, the second adding a banner
and a status table while the export runs. The `Standard` layout lists the
address-ordered `index.jsonl` that every non-stream CLI export writes
(`crates/unlace-cli/src/project_stream.rs (address_index)`). `Document`, the
layout the wasm `project` command renders, is the same without that entry,
because that one-document export carries no index.
A third layout, `Progress`, is only ever rendered while a run is going: a
`--progress` export writes the `Standard` artifacts at the end, so
its running README inventories those, adds the feed form of `index.jsonl` and
`.streaming`, and says the `.c`/`.h`/`.asm` do not exist until the export
completes; the completed export writes the `Standard` README itself.

**The graph document.** `unlace decompile-graph`
(`crates/unlace-cli/src/decompile_graph.rs`) is another additive reader
of completed program state: one JSON document holding every discovered function
with its recovered signature, parameters, C body and assembly, plus the call
edges between them. It adds no analysis facts, mutates no IR and changes no
existing C rendering, so it has neither an option row nor a DIV entry. The
field-by-field schema is `docs/cli.md`; what follows is why the document says
what it says.

Every question the document answers is answered by the surface that already owns
it, because two surfaces disagreeing about one program is the failure mode here.
Which entries exist and which of them have bodies is the whole-binary target
policy of §0.2 (`function_entries_canonical` for the rows,
`crates/unlace-cli/src/decompile_all.rs (resolve_targets)` — i.e.
`function_entries_executable` — for the bodies), so an address that is callable
but not executable content is a labelled row — `import` for a pointer slot the
program calls through, `data` for a named address that is simply not code —
rather than a body lifted out of a pointer table. Naming such an address with
`--addr` does not buy an exception: the row would then contradict its own `kind`,
and what the run produced would be a plausible-looking function lifted out of a
pointer table. What a function *is* comes from
the shared per-function classifier
(`crates/unlace-console/src/classify.rs`), the same one the browser
inventory groups by. Bodies and parameters come from the shared decompile loop
(`crates/unlace-console/src/project.rs (decompile_targets)`), which
isolates a failure to one record — and that record's `error` is carried into the
document, so a consumer counting functions is not silently counting a subset.
Assembly comes from the listing walk
(`crates/unlace-cli/src/disassemble.rs (function_listing)`), so an
undecodable byte inside a body is a `.byte` row and not the loss of the whole
listing. Edges come from the reference index `unlace xrefs` answers with, through
the same call-graph model `--reachable-from` walks
(`crates/unlace-cli/src/callgraph.rs (CallGraph::callees_of)`).

The CLI graph module owns inventory containment, reachability and caller
completeness queries. Its scheduling module,
`crates/unlace-cli/src/callgraph/plan.rs`, owns the iterative SCC walk
and recursion policy used by callee-first decompilation. Object-file consumers
share `crates/unlace-cli/src/image.rs`: they read the selected Mach-O
slice, and a TE input as its PE view
(`crates/unlace-analysis/src/loader/objectview.rs (te_as_pe)`). These boundaries are
shared by the command drivers without changing edge rules or output ordering.

**Both ends of every edge are rows of the same document.** A reference into the
middle of a body resolves to the body, and one that lands in no discovered
function at all — a `CALL 0x0` off a nulled relocation, a branch into a gap
between entries — is not a call-graph edge and is not emitted, because a
consumer that has to model containment itself to use the edge list has been given
the wrong list. An edge's kind is the `unlace xrefs` kind, so the document and that
command cannot describe one program differently: `call`, `jump` for a tail call or
a branch into a neighbouring entry, and `data` for a function whose address is
materialized. The third is not optional decoration — it is how `main` has a
caller at all in a glibc program, where `_start` hands it to `__libc_start_main`
as a pointer, and dropping it would under-report exactly the indirection an
obfuscated program leans on. A materialized address that does not land on a known
function entry is not an edge (that is a string or a global, not a callee), and
where a caller both calls a function and mentions its address, the one edge
carries the stronger of the two kinds. A computed call whose destination is not a
decode-time constant has no static target and therefore no edge at all; it is
reported as `hasIndirectCalls` on the row that contains the call site — `CALLIND`
only, folded onto its function by the same ordered containment that decides which
function an instruction's references are listed under
(`crates/unlace-analysis/src/listing/xrefs.rs (XrefIndex::has_indirect_calls)`)
— while a forwarding veneer's `jmp [slot]` is an indirect *branch* whose
destination is in fact known, and is reported as `forwardsTo` instead. An
imported API call, `call qword ptr [slot]`, is the case where a `CALLIND` *does*
carry an edge: the slot is a decode-time constant the reference walk reads out of
the instruction (§1.6), so the row is both an edge to the import and
`hasIndirectCalls`. A proven immutable relative ELF slot adds a Call to the
actual callee and a separate Read of the slot (§1.6). The physical
`hasIndirectCalls` flag still applies. An import slot
is only recoverable where the jump names it as a decode-time constant, so an
AArch64 stub that computes it across `adrp`/`ldr`/`br` is a `thunk` row with a
null `forwardsTo`.

**Ordering is total, so two runs of one command are byte-identical.** Function
rows are entry-VMA ordered; each caller's edges follow in first-reference order
with a contiguous zero-based `calleeOrder`, deduplicated on the callee. The key
is `address` and only `address` — a name is not unique in the document, since a
thunk, the pointer slot it forwards through and the callable they stand for are
three rows under one name.

**The document is C.** `codeC` names its language, so this surface refuses any
other rather than half-honouring the request, exactly as the project export does
(and it is excluded from the same auto-language policy, so a rustc-built binary
does not silently produce Rust in a field called `codeC`).

**Absent provenance is `null`, never a placeholder.** `analysisImageBase` is the
PE optional-header ImageBase when present and otherwise the lowest non-empty
loadable segment VMA, keeping it in the same static VMA space as the function and
edge addresses; a relocatable object has no comparable static base and reports
`null` rather than its synthetic loader layout. A field that could never be
filled is not carried: the loader retains no library-module mapping, so the
document has no module-qualified callee rather than a key that is always `null`.

## 9.8 The per-function type-definition preamble (`structdefs`)

The composite definitions §9.7 renders exist only on the whole-program
surface. A single function printed to a terminal gets none of them: a body that
reads `f->_flags` names `FILE` in its signature and nothing says what a `FILE`
is, so the layout the decompiler recovered — the thing the field accesses are
printed *against* — is invisible on the surface most callers actually read.
`option structdefs on` (P9 sub-decision `type-definition-preamble`, default off)
prints it, above the function, the way angr prints its typedefs.

**What the preamble contains** is the definable types that function's own C can
name: composites, enums and typedefs, never core types.
`crates/unlace-emit/src/p9_emit/structdefs.rs
(referenced_types)` collects the function's semantic type surface — the
prototype's return and parameter types, every Varnode data-type, and every
mapped Symbol type behind a HighVariable — and walks each one's dependency cone
(`structdefs.rs (visit)`): the typedef base first, then the component
sub-types `substrate/dtype.rs (Datatype::get_depend)` reports — a pointer's
pointee, an array's element, a struct's fields — pushing each definable type
after everything it depends on. The result is definition-before-use over
exactly the referenced subset, which is the order §9.7's
`TypeFactoryImpl::dependent_order` produces over the whole factory, computed
here from the roots instead so a whole-binary run costs the types a function
touches rather than the types the program interned.

**Those roots are chosen to be a superset of what the printer spells.** Every
type name in the emitted C is read off one of them — a local declaration off a
high or its mapped symbol, the signature off the prototype, a cast off the
Varnode type it casts to — so the preamble cannot omit a definition the body
refers to. Collecting from the emitted token stream instead would be exact for
names that print, and would miss the struct behind `p->field_0x8`, whose tag
name the C never prints at all. The cost of the choice is the opposite error: a
type carried by a Varnode that contributes no token can be defined above a
function that never names it.

**One renderer, two surfaces.** `printc/
(PrintC::emit_type_definition_preamble)` hands the subset to the same
`printc/ (render_type_definitions)` §9.7 builds the export's `.h` type block
with, so a preamble line and a header line for one type are the same line: the
forward-declaration block first, then bodies, an incomplete struct printing as
`typedef struct FILE FILE; /* opaque */` (plus its storage-only body when it
has a width), a padding gap as `undefined1
_pad<hexoff>[N];`. It is emitted as whole lines rather than tokens, before
`begin_function`, because a type definition has no `PcodeOp` or `Varnode` for
the markup back-end to bind to. A `unlace decompile-project` export therefore
*suppresses* the preamble in its bodies
(`crates/unlace-console/src/project.rs (decompile_pulled)`): those
bodies include a header that already carries every definition, and printing them
again above each body would redefine them. The suppression is keyed on a batch
option that says exactly that — *this caller renders a header that defines these
types* (`DecompileOptions::header_carries_types`, set by the export surfaces and
by a `--jobs` worker serving one, which is the worker the export asks for the
`.h` type block with `--jobs-types`). It is deliberately **not** keyed on
`want_proto`: `unlace decompile-graph` asks for prototypes too, and its document
is per-function C with no header artifact, so it keeps the preamble inside
`codeC` exactly as `decompile-all` keeps it in `code`. The preamble is
documentation rather than a translation unit — a `undefined1` padding member
needs the export's recompile prelude to compile — which is the other half of why
the definitions stay in the header on the surface that is meant to rebuild.

**Two disclosed roughnesses.** A definition whose name is also a function name
prints directly above that function's own definition: `typedef struct stat
stat;` over `int stat(char *a0,stat *a1)` is not a translation unit a compiler
accepts, and the export's `.h` says as much where it drops such a prototype
(§9.7). The preamble does not apply that guard — it is documentation, and
hiding the layout of `stat` from the one function that is about to use it costs
more than the collision does. And the over-inclusion the Varnode-rooted walk
buys (above) is real: a function whose only contact with `FILE` is handing
`stdout` to a callee still gets `FILE` defined above it. On a stripped corpus,
where a libc shell has no members and so pulls nothing else in, that is about one
definition in seven (55 of 367 over stripped `cmp`, `od`, `find`, `tar`); on
their unstripped twins it falls to 50 of 10,912, because a DWARF type the body
does not name is almost always a dependency of one it does.

**The preamble is C, and says so by declining.** The renderer builds the
project export's `.h`, so its output is C whatever the active output language
is: under `--language rust` a `struct X { … };` block carrying Rust-spelled
field types would be neither valid Rust nor readable C. `unlace
decompile-project` refuses a non-C output language outright for exactly that
reason (§9.6, §9.7); the preamble takes the same decision one step smaller —
it declines, and the body is emitted as it would have been. Teaching the
definition renderer the language plane is that plane's work, not this option's.

**The machine-readable half.** `decompile_drive.rs
(extract_type_definitions)` reports the same set as the `types` array of a
`unlace decompile-all --json` function record: one object per type carrying its
name, its definition text (`structdefs.rs (definition_text)` — the body for
a complete composite, the enum block, the typedef line, or the opaque forward
declaration) and its size, so a consumer reads a recovered layout without
parsing C out of `code`. The key is always present and is empty unless the
option is on: the array and the printed preamble are one decision. The factory
can hold two data-types under one name — a DWARF image carries both the
forward-declared `struct _IO_FILE` and the defined one — which the rendered text
already resolves by printing one forward declaration and one body;
`structdefs.rs (dedup_by_name)` applies the same rule to the records, since
two entries for `_IO_FILE` reporting size 0 and size 216 is a contradiction a
JSON consumer has no way to resolve.

## 9.9 Constant addresses named as globals (`globalref`)

A pointer-typed constant that no global Symbol covers has exactly one spelling
in the pointer arm of `printc/ (PrintC::push_vn_explicit_ir)`: the forced-hex
integer behind a typecast, `sub_e4ca((struct_2 *)0x2b080)`. Upstream reaches a
name only through `coreaction_render.rs (ActionConstantPtr)`, which links a
constant to a Symbol that already exists, and a stripped image has none for most
of its data — while unlace prints `dat_2b080` two statements away for the same
address, because *reading* an unnamed global goes through the unnamed-location
leaf (§9.3), which names it. The type campaign made the cast commoner rather
than rarer: once a callee's parameter is recovered as `struct_2 *`, the
constant a caller passes it is typed `struct_2 *` too, so `sub_e4ca(0x2b080)` at
the campaign baseline became `sub_e4ca((struct_2 *)0x2b080)` (572 such casts on
the functions unlace and IDA both emit before the campaign, 1,118 after it). IDA
prints `sub_E4CA(qword_2B080)` and no cast.

`option globalref` (P9 sub-decision `constant-address-global`, default **on**)
prints such a constant as `&dat_<addr>` — the name the unnamed-location leaf
already uses, or `DAT_%08x` under `namestyle ghidra` — and records the global as
an object of the pointed-to type. The expression then has exactly the constant's
pointer type, so the cast is gone because the object is declared at that type,
not because it was suppressed, and its value is the address it replaces
wherever `dat_<addr>` is placed at `<addr>`. The decision is
`crates/unlace-emit/src/p9_emit/globalref.rs (Plan::decide)`,
consulted at the top of the pointer arm after the string probe (§9.4) and
before the NULL token and the cast; `printc/ (PrintC::push_global_ref_ir)`
emits the `&` and the name, bound to the constant Varnode for markup.

**Where a global can be.** The object loader classifies its sections once
(`crates/unlace-analysis/src/loader/globalref.rs
(holds_program_objects)`): an allocated section of initialized, read-only or
zero-filled data is a place a program object can live; code is not, a TLS
template is not (its addresses are offsets, not run-time locations), and
neither are the tables the toolchain and the run-time loader own even when
their kind says data — `.got`, `.plt`, `.eh_frame`, `.gcc_except_table`,
`.interp`, `.dynamic`, lld's `.relro_padding` (the zero-filled tail it pads
the RELRO segment to a page with, where an integer argument such as curl's
option `0x2712` would otherwise name a global), the PE
import/export/exception/relocation directories, the Mach-O symbol-pointer and
unwind sections. The merged ranges reach the
engine as `infra/architecture.rs (Architecture::globalref_ranges)`, installed by
the object bootstrap beside the `litpoolconst` ranges; every path without a
section table leaves them empty, so the rule is inert for the XML datatest
corpus.

**What one function knows.** `globalref.rs (plan)` walks the function
once when its document starts, and records three facts:

- the constant values the function reads *as numbers* — a non-pointer constant
  read by an ordering compare, a multiply, a divide, a remainder or a shift
  (`inferfuncentry.rs (reads_as_integer)`, the question the function-entry
  escape asks of a constant that lands on a function entry: coreutils `tail`'s
  `BUFSIZ` is `0x2000`, which is that image's `_DT_INIT`);
- every direct access to the default data space — the `dat_<addr>` the body
  reads or writes — by start, width and type;
- for each in-range constant address, the pointed-to types the function reads it
  at: through `void *` only, at one other type (a `void *` use besides it is
  fine), or at two (`Seen`).

**What it refuses.** The constant keeps its cast when the address lies outside
every range (a pointer-typed `0x1`, `0xffffffff` or `-1` is not an address, and
is 21% of the corpus's constant casts); when a global Symbol already covers it
(that is `ActionConstantPtr`'s case, and minting a second name would collide);
when the same function reads the value as a number; when it also reads or writes the storage
directly at another start, width or type — `sigemptyset((sigset_t
*)0x2b460)` beside `v2[1] = (void *)dat_2b460;` in `ls` would declare a
`sigset_t` the next statement reads as a pointer, and a direct `int` read beside
an `unsigned int *` use would change what a compare on the direct read means once
the header declares the global; and for a pointer to code. A refused
constant at the start of storage the function also reads or writes directly
casts that global's address, not the bare number:
`put((struct_0 *)&dat_30004060)` beside `v1 = dat_30004060;`
(`globalref.rs (Plan::accesses_directly)`). The header declares the name for
the direct access anyway, and a bare address is wrong wherever the image is not
loaded at its link address, as in a PIE (gcc torture's `20051110-2`:
`((char *)0x4018)[v2]` beside `dat_4018 = ...` crashed). An `undefinedN` direct
read is accepted against an unsigned integer of the same size, since that is the
C type the export's prelude defines it as, and an unknown read or pointee is
the same object as the type the surface declares it as (`spelled_alike`: a
one-byte unknown is `char` under `realtypes`). A `void *` constant needs one more
thing: the declared object's pointer must convert to `void *` exactly as the
cast did, which C does for an argument (including a `void *` operand of a
`repstring` copy, fill or compare builtin, 03-ssa §3.5), a returned value, a copy
or store into `void *` storage and an equality test against another `void *`, and
does not for a compare against a pointer of another type. An address the function only ever
uses through `void *` is declared at the one type it reads the storage at
directly (`Plan::direct_type_at`), or as the unknown byte.

**A narrow read of a wider global.** One unnamed integer a function reads at a
narrower width than it stores it at (clang's `mov eax,[b]; and eax,[c];
mov [b],rax` for `uint64_t b; b &= c;`) printed `dat_4018` at both widths,
which the header cannot declare (it is read at two types). On a little-endian
image the narrow read is the low bytes of the wide object, so
`globalref.rs (Plan::widened)` names the wide one, `direct_objects` reports only
it, and the printer casts the read (`printc/symbols.rs (narrow_global_read)`):
`dat_4018 = (unsigned long)((unsigned int)dat_4018 & dat_4050);`, as Ghidra
prints it. Every direct access over the wide object must start at its address
and be unnamed integer storage, and every narrower one must only be read (a phi,
an INDIRECT or a truncation of the same storage is not a store): a narrow store
is not a cast. A big-endian image or a float read keeps both widths.

**An access printed at no type of its own.** gcc -O2's `t->link = tasklist; ...
tasklist = t;` reads the global into an `undefined8` varnode the body prints only
as `v1 = (unsigned long)dat_4090;`, and the store is `unsigned long *`; each call
and store between them also carries the `undefined8` value along through
INDIRECTs that print nothing. The header saw `dat_4090` at two types and declared
neither. `globalref.rs (untyped_access)` marks a direct access the body never
stores and reads only through INDIRECTs, phis and explicit integer or pointer
casts of its width, and `direct_objects` drops it when the function also has an
integer or pointer access of the same start and width that is not such an access
(`Plan::typed_elsewhere`). The cast compiles against that declaration and keeps
its bits (an integer-to-pointer cast of one width does not change them). Beside
a float or record access, or alone, the untyped access is still reported.

**Names the C printed.** The plan sees every varnode at an address, and each carries the
type its own producer gave it: the copy a call carries along, a loop's phi, a value
no statement prints. One global the C names once (`dat_402c = (float)x;`) was then
several accesses at `float` and at an undefined word, and the header left it
undeclared as read at two types (`globalref.rs (Plan::printed_direct_objects)`). The
printer records the varnodes whose names it spelled (`printed_vns`, filled by `push_atom`),
and the export declares from those: at a start where the C printed at least one access,
only the printed accesses count, and the accesses of one start and width are one
storage, so one HighVariable, typed by the member that ranks best, as
`getTypeRepresentative` does. A start none of whose accesses is known to be printed
keeps every access it had.

**Pieces of one object.** A function that stores a wide global as a whole and reads or
writes a part of it (gcc's `movl` of `"abc"` beside a `movabs` of eight bytes, a four-byte
read of the upper half) names `dat_4040` and `dat_4044`, whose bytes overlap, and two
`extern`s would make one storage two objects. `pieceviews.rs` handles each
connected group of overlaps whose lowest start holds every byte of the group: that
owner is declared as it is used and each other start is a macro over its address,
`#define dat_4044 (*(unsigned int *)((unsigned char *)&dat_4040 + 0x4))`, so a
store through either reaches the same bytes. Each start must have one
declaration, a name nothing else in the export uses, and a size of one, two,
four, eight or sixteen bytes (the prelude's `undefined3` or `undefined7` is wider than
its decompiler size, and a store through it would write past the owner); a group
that fails any of these keeps the comment. Character-array groups stay with
`stringoverlaps.rs`. `globalref.rs (Plan::widened)` accepts pieces inside the wide
object when a narrow read at its start is printed as a truncation of it.

**Storage no image holds.** An unnamed location below the first page, in an image whose
sections the loader reported (`*(char *)0 = 0;` in a function that is only run
when the test passes, a field of a null record), is no global the header can declare.
`printc/symbols.rs` prints it as the memory at that address, `*(unsigned long *)0x18`,
instead of the undeclared `dat_18`.

**Two pointed-to types.** An address the function uses at two pointed-to
types says nothing about the object behind it: clang -O3 passes a `static
char result[100]` to `__strcpy_chk` as `char *` and walks it as `unsigned char
*`. It is declared like a `void *` use, at the one type the function reads the
storage at directly or as the unknown byte, and each reader whose pointed-to
type is not that one casts the address: `__strcpy_chk((char *)&dat_4020,a0,100)`
beside `v2 = (unsigned char *)&dat_4020;` (`Plan::decide` returns the cast).
Before, both kept the bare number, which a recompiled PIE dereferences at the
link address and crashes.

**A data address stored as a word.** `ActionConstantPtr::isPointer` also lets
a constant a COPY moves be a pointer, once a Symbol covers it. A stripped image
has no Symbol, so an integer constant of pointer width that a STORE writes
(`*a6 = 0x39800;` through an `unsigned long *` out-parameter) or a COPY writes
into a global (`dat_4028 = 0x4038;`, gcc's `p = &c;`) stayed a number. When the
value lies in program data, passes `isPointer`'s mask filter (`bit_transitions
>= 3`), is not type-locked, and the function never reads it as a number
(`globalref.rs (stored_word)`), it names the data behind a cast to its own
integer type, `*a6 = (unsigned long)&dat_39800;`, so the stored word keeps its
type and value (`Plan::decide_stored_word`). The object is declared like a
`void *` use, or at the type a pointer reader of the same address names. A copy
into a register or a local is not such a store, since the value may go on to
arithmetic there. In a position-independent x86-64 image (`Architecture::
image_pic_x86_64`) a constant the instruction spells outright, as an immediate
or a displacement, is a number (`globalref.rs (spelled_in_pic)`): the code
reaches its own data RIP-relative, and Stanford's `seed = 74755L`
(`movq $0x12403,seed(%rip)`) would otherwise name a `.bss` object. The same
fact holds in `ActionConstantPtr::isPointer` (`coreaction_render.rs
(is_pointer)`) for a constant read where its instruction spells it, so it is
no pointer at all: gcc links `.init` at 0x1000, and clang's `return 4096;` and
`while (p[n] != 4096)` printed `return _DT_INIT;` and `!= _DT_INIT`, the
single-bit escape for an exact function entry taking the number for `_init`. The same
holds for an argument to a callee whose prototype
nothing states (`isPointer`'s CALL arm): its recovered parameter is an integer
only because the callee's own recovery saw a register, and gcc's `wrap(&G, ..)`
printed `sub_1169(a0,0x4018)`, a number a recompiled PIE passes unrelocated;
it prints `sub_1169(a0,(unsigned long)&dat_4018)`. A callee with a locked
prototype (a header's, a library's) keeps the type it states.

**The end of a table.** A loop that walks a table with a pointer stops at the
address one past its last entry, `while (v16 != (unsigned long *)0x3d28)` for a
13-entry table at 0x3cc0 in g++ -O1. That address belongs to no object and may
lie outside program data (here in `.dynamic`). A pointer-typed constant that an
equality or ordering compare tests against a pointer that walks, through joins,
copies, casts and constant steps, from a single named start of the same
pointed-to type is that start plus an element count, when it lies above the
start by a whole number of elements and at most 64 KiB past it:
`v16 != &dat_3cc0 + 0xd` (`Plan::decide_end_pointer`).

**The declaration.** `decompile_drive.rs (extract_global_objects)` reads back
off the printer, after `print_c`, every address the function named and every
piece of unnamed program data it read or wrote directly, each with the C
declaration the structure-member declarator builds for it (`printc/
(declaration_text)`), its size, and whether it stood for `void`, was a direct
access, or is a record or union. They travel as `FuncResult::globals`, which
the `--jobs` wire carries like the type records, and
`crates/unlace-console/src/project.rs (global_declarations)` turns
them into one `extern` line per named address in the `decompile-project`
header, in a block of its own between the type definitions and the
prototypes. The header can hold one declaration per address, and every
function declares the object at the type *it* uses it at, so the choice is
constrained by what the declaration does to the other functions: it is what
every direct `dat_<addr>` read and write compiles against, and a scalar of
another type than theirs would silently change what they compute — a signed
compare turned unsigned, a store truncated — where a pointer of the wrong
type in a body that takes the address is a diagnosed mismatch. So a record or
union some function takes the address of wins, the larger first (a scalar
access of it does not compile at all); otherwise the one type the direct
accesses agree on; otherwise, when the program reads the address directly at
two types, nothing is declared and a comment says why; and with no direct
access, a type is preferred to the unknown byte a `void *` use stands for,
then the larger object, then the declaration more functions make. Every other
type is listed in a comment on the line. Over the 45 exports of the cast
corpus that is 891 declarations, 173 of them with such a comment and 60
addresses left undeclared; `gcc -fsyntax-only` reports 36,471 errors against
36,648 without the option, because direct reads of a now-declared name
compile, and 15,348 warnings against 14,962, the difference being the
incompatible-pointer warnings of those 173 addresses and pre-existing
diagnostics a declared name lets the compiler reach. An array is not a record
for this purpose: it decays to a pointer, so a scalar compare against it
compiles to something else. `project.rs (names_any_type)` reads the
declarations too, so a `struct_N` that only a global names is still redone by
the `structsynth` convergence sweep and kept by the header's type pruning.
A `dat_<addr>` the functions only read and write directly, with no function
taking its address or indexing it, is declared too, by the same rules: the one
type the direct accesses agree on, or nothing and a comment when they disagree.
Without that declaration an otherwise complete exported function using an
ordinary scalar global did not compile. Such a name is left undeclared, with a
comment naming the other global, when its bytes overlap another address the
functions name (an 8-byte store `dat_4020` and a 4-byte read `dat_4024` of its
upper half, as gcc merges adjacent field stores): two declarations would make
one storage two objects, so a store through one would never reach the other.
An address some function takes keeps its declaration either way.

Named global references retain whole mapped declarations through
`crates/unlace-emit/src/p9_emit/namedglobals.rs`. The C printer
records the actual emitted name only when a mapped data object is referenced,
including field and array accesses. Storage base, extent, and whole symbol type
must agree with the mapping; split or uncertain mappings are not guessed. The
per-function collection resets at each print and excludes substituted literals,
stack objects, and function symbols. Project extraction includes these facts even
when synthetic address naming is disabled. Whole symbol types describe the
object declaration, rather than the scalar type of a partial access.

An integer `INT_ADD` of a constant and a non-pointer offset can still compute a
pointer: a declared pointer member stores it, or a CAST or COPY consumes it at a
pointer type. When types are printed (a project export or `structdefs`), the
pointer is the target's width with byte-sized words, the constant addresses a
complete named data object, and the other operand is an index the binary scaled,
widened or masked (a multiply or left shift by a constant, a sign or zero
extension, an AND with a constant below 0x10000 such as the `index & 0x3c` a
compiler folds `((index >> 2) & 0xf) * 4` into, a sum of those, through CASTs
and COPYs that are not from a pointer),
`printc/ (op_named_pointer_add_ir)` relocates
the constant through `namedglobals.rs (object_address)` and keeps the
addition at pointer width, `(float *)((unsigned long long)((unsigned char
*)&arena + 0x40) + index * 4LL)`, so the byte offset is not scaled again and
the recompiled pointer lands inside the generated object rather than at the
original binary's address. A consuming CAST already spells the pointer type,
so the printer adds the pointer cast only when nothing else does. Any other
operand (a parameter, a load, a value cast from a pointer) may itself be an
address, making the constant a byte offset that merely falls inside a global
(`heap + 0x4060` beside a `gbuf` at 0x4040); relocating it would move the
pointer into the global, so it keeps the raw constant. Integer results,
unmapped constants, and other output languages print as before.

A scalar named object is not simply declared at its symbol's type, because the
body reads it at the type the printer gave each varnode, and an image symbol
is usually an undefined type the prelude spells unsigned (`undefined4` is
`unsigned int`): declared so, `if (count <= -1)` becomes an unsigned compare
that is always true, `total >> 2` a logical shift, and `scale * k` integer
arithmetic converted to a double, all without a diagnostic. The printer
therefore records each whole-width read and write, whether it prints the
global's own varnode, a register copy merged into its variable, or the value a
dereferenced `&name` loads or stores. A read whose uses keep its bits under any
integer of its width (a copy, a return, a call argument, a store, a
truncation, a same-width cast, an equality at `int` width or wider or with
zero, wrapping arithmetic whose result is assigned, or an assignment of the
value a dereferenced `&name` loads to a variable of its own) accepts the
symbol's type. The global's own varnode, or a register merged into its
variable, is judged by its uses however it was defined: after `g = *p`, the
reads of `g` print as `g`, so a load defining it says nothing about them.
A read that an ordering, a division, a
remainder, a right shift or an extension reads, directly or through
arithmetic printed inline, needs the signed or unsigned integer of its width,
and a float operation needs the float. A pointer or float varnode names its
own type, and a use outside these makes the read a conflict. A store of an
integer or pointer keeps its bits under any integer declaration, so stored
types count only where a float is involved or nothing reads the object. A
function whose reads all accept any integer declares the symbol's type as a
placeholder that yields to the integer type the other functions agree on;
disagreeing types, or a placeholder against a pointer or float, are reported
as read at two types and left undeclared, the existing rule for `dat_<addr>`.
An unnamed object every direct access reads at one width, as an integer of
either signedness or as a truth value (`bool`), is one object C converts
between, and is declared once at the integer (`project.rs
(global_declarations)`, `is_bool`): coreutils `tail`'s `dat_1a020 = v4 ==
0x6e;` beside a `char` read of the same byte was left undeclared, and the
function did not compile.

The header exporter diagnoses one name at multiple addresses and multiple names
sharing one address instead of silently combining or splitting their storage.
Whole named objects also retain the independent-storage overlap guard; overlapping
views require shared storage instead of separate declarations. A connected group
of consistently typed, fixed-size character arrays can share its earliest array
when that array contains every byte of the group
(`crates/unlace-console/src/stringoverlaps.rs (declarations)`). The
header declares that owner once and defines each contained name as an array
lvalue at its byte offset into the owner. This preserves array extents, address
taking, shared writes, and relocation when the owner is linked. A conflicting
name or type, a name used by a parameter, local, or member elsewhere in the
emitted C, an uncertain extent, a non-character view, or a group extending
beyond the owner keeps the existing diagnostic; no independent overlapping
objects are declared. Streaming exports retain the name evidence before discarding
each function body, so the same collision checks apply regardless of arrival
order. A header built without complete body evidence keeps the diagnostic.
With `globalref`
on, a native `void *` constant into a complete mapped object is rendered relative
to its base, including interior field addresses, and so is a constant pointer to
a scalar (an integer, `bool` or float), which needs no type definition to read:
`a0 == (char *)((unsigned char *)&s_4010 + 0x4)` for `a == temp+4`. A call
argument is left out of the scalar case: a `char *` into read-only text there
is mostly a tail-merged literal (`nanf("")` pointing at the end of `"%f\n"`),
not an offset into the string whose symbol covers it. Requesting
type definitions (`structdefs on` or the shared header of a C project export)
extends this to every typed object pointer. An explicit cast retains
the requested pointee type, even when a byte array owns the storage. Function
pointers keep their separate rendering. Loader metadata remains numeric: only
addresses in the loader’s program-data ranges can name relocated objects. This
preserves relocation of
the object when the generated C is linked. Split mappings, uncertain extents,
non-byte-addressed spaces, shadowed names and names requiring scope or identifier
rewriting keep the existing rendering.

**An indexed table is an array (`elemptr`).** With `elemptr` on (05-types
§5.2), a constant address that is the base of a `PTRADD` indexed by a computed
value is an array's first element, and `plan` records it (`Plan::indexed`). The
name then prints without the `&` (`printc/ (PrintC::push_global_ref_ir)` asks
`Plan::is_array`): `dat_4020` already has exactly the constant's pointer type in
C, so `dat_4020[v1]` is the same address and the same element as
`*(unsigned char *)(v1 + 0x4020)`. `extract_global_objects` declares it `T
dat_4020[]`, an array of unknown length, and `global_declarations` prefers that
declaration over a scalar one another function makes when no function reads the
name directly: an indexed body does not compile against a scalar, and a direct
read does not compile against an array, so with both present the address is left
undeclared with a comment, like two direct types. Two functions that index the
address at different elements (`char dat_4020[]` and `unsigned char dat_4020[]`)
leave it undeclared with a comment too: a body reads `dat_4020[i]` at whatever
element the header declares, so either declaration would change what the other
body computes. The batch's agreement pass (05-types §5.2) keeps that from arising
within one process; a sharded `--jobs` worker cannot see the other functions, so
it names no table an array at all (`Funcdata::unlace_elemptr_objects`), nor does
any run of several functions that is not the callee-first batch, and a pool
prints what the serial run with `--option protoorder off` prints. An
array whose storage this function also reads or writes directly keeps its cast
(`DirectAccess`). With `elemptr` on, `plan` also takes an undefined word
(`undefined2 *`) and an unsigned word of the same size read at one address as
one object, named by the unsigned one, the way `same_object` already reads a
direct access (`Seen::merge`): a caller that copies `0x4b000` into a pointer
variable and passes it to a callee whose parameter `elemptr` declared `unsigned
short *` reads the address both ways, and would otherwise lose the name to the
two-type refusal. A global no symbol names that a function reads directly and
`elemptr` typed an element pointer (`dat_5068 = malloc(0x100)`, `dat_5068[i]`)
is declared in the header too, `extern char *dat_5068;`, although no function
takes its address (`GlobalInfo::elem`): its subscripts read the element that
declaration names. A Varnode of that storage at another type, such as its value
before a call, which nothing prints, is not a read of it at that type, because
every walk over the Varnodes holding it agreed on the pointer.

**The value is the binary's.** `crates/unlace-cli/tests/decompile_all_cli/
(a_constant_address_named_as_a_global_round_trips_through_the_printed_c)`
exports a non-PIE fixture whose data has no symbols both ways, compiles each
witness caller exactly as printed against the export's own header with gcc and
clang, links it with every `dat_<addr>` placed at `<addr>` and the fixture's data
mapped where the binary keeps it, and requires the printed callers to compute
what the binary computes, with the option on and off: a record, two scalars, a
table and its one-past-the-end, a `void *` libc argument, a pointer compare and
a `char *` that is not a string, and four controls that keep the cast.

**Measured.** Over the 45-binary cast corpus (coreutils `fmt`, `ls`, `sort`, `du`,
`cp`, `tail`, `wc`, `grep`, `gzip`, the four diffutils, `tar` and `find`, each at
O0, O2 and O2-noinline) every one of the 1,883 lines the option changes is the
`(T *)0x<addr>` → `&dat_<addr>` substitution and nothing else, removing 1,979
casts; with the option off the output is byte-identical to the build without it.
On the 4,815 functions unlace and IDA both emit, casts fall from 45,126 to 44,001
and no function gains one. Variables and types are untouched, so `type_match`
cannot move (1,609 perfect functions in both arms of the 444-slice sweep).


Declared function-pointer types retain their embedded prototype in C declarators.
The modifier walk includes the function's argument suffix and continues through
its return type. Callbacks therefore emit as `void (*callback)(int4 *)`, including
when passed a frame object that the callback can modify, rather than as a byte
pointer with a call applied to it.

An incoming high variable bound to a function-parameter symbol is declared in
the signature. The local declaration walk uses that recorded identity before
its storage fallback in every mode: a later asserted local in the same register
must not hide the input's category or cause its body references to be renamed
to an uninitialized local.

When `stackviews` is on, a multi-byte LOAD or STORE through a reinterpreted
pointer uses `__builtin_memcpy` and a typed C compound literal. Casting a word
pointer over an integer local does not establish C aliasing: both GCC and clang
can otherwise optimize a later integer read to its old initializer. The copy
preserves the bytes and evaluates the pointer and value once. This fallback is
C-only and bounded to scalar accesses of 2, 4 or 8 bytes. With `stackviews` off,
a function that recovered narrow-parameter backing copies only accesses that
resolve inside that backing; other reinterpreted pointers keep their ordinary
dereference.

Bounded indexed accesses into a recovered backing object also copy their bytes,
including one-byte loads and stores. The byte pointer starts at the whole backing
object, with the original constant displacement and scaled index terms. Indexing
from the address of a struct field would leave that C subobject at the next field,
even when both fields occupy the same physical frame extent. The emitter checks
that the address interval and access width fit the containing symbol, and leaves
unresolved cases unchanged. Ordinary byte accesses keep their existing syntax.

`stackassign.rs` handles direct scalar assignments into a type-locked frame
layout that declared call uses reinterpret as another object. The declared layout
is retained. Stores copy bytes from a scalar compound literal at the original
displacement instead of assigning a pointer to a struct or imposing the declared
field's numeric type on a later incarnation. COPY and same-width CAST retain the
source representation; computed stores use the opcode's result type, including
floating arithmetic and numeric conversions. A recovered standalone byte-array
local that receives a same-width floating representation uses a byte-copy store
from the scalar expression, including any preceding numeric conversion. One-byte
SUBPIECE reads defined by that floating transfer use byte subscripts at the target's memory offset,
rather than passing an array to an integer helper. Opaque vector lanes retain
their separate option-controlled rendering.
A scalar write into a declared
byte-array member takes this byte-copy path even when the call's record layout
agrees with the local layout: the member has no scalar C assignment type, and
copying a float must retain its representation instead of casting it to an array.
An explicit register or unique definition bound to a local frame Symbol follows
that Symbol's unique stack mapping and member displacement for a byte-array
member store whose value would otherwise render through a byte-array CAST.
Other register or unique definitions, including stores into scalar members,
retain their existing rendering. Ambiguous storage mappings and bindings
outside the local scope do not qualify. Implied same-width CASTs to the byte-array view are peeled before selecting the
scalar representation; numeric conversion opcodes remain part of the expression.
A byte-array member receiving an implied nonvolatile memory read retains the
source pointer and read context, even through same-width COPY/CAST wrappers or
when the LOAD itself defines the mapped member.
Numeric conversions and computed expressions remain scalar transfers. For
byte-addressed source storage with matching endianness, `__builtin_memmove`
retains the original load-before-store behavior when addresses may overlap.
Integer bit patterns are printed as
unsigned constants, while named pointer constants retain their address provenance.
Equal-width signed, unsigned and unknown integer views remain compatible and
keep ordinary scalar assignments; the fallback targets incompatible layouts or
representations rather than changes of integer signedness. Conditional and
short-circuit boolean assignment recovery retains explicit branch statements
when an arm requires this storage-copy path or a changed-byte transfer. A
ternary or boolean assignment would otherwise bypass byte-store emission and
assign to an artificial partial field of the declared layout.

`stackbytes.rs` follows byte provenance through COPY, same-width CAST,
PIECE, SUBPIECE, zero extension and byte-aligned logical shifts. With
`stackviews on`, a write that preserves bytes of the same physical backing
copies only its changed contiguous ranges. Each range uses a byte-array
compound literal, so a three-byte write never invents a scalar or struct
field and never reads untouched upper bytes. The preserved source must be
bound to the same backing symbol; an incoming formal at the same stack
address is a separate value. Full-width integer bits assigned to an aggregate
view use the same byte path. Unsupported expressions retain ordinary emission;
the provenance walk is bounded to eight-byte values and 32 levels.

The byte walk carries source storage identity, projected offset, and original
read operation separately from a merged HighVariable. A projected global read
therefore renders from its physical data-space address instead of using the
merged stackview name. Mutable LOADs and implicit global reads can be moved to a
store only within the same block and across no write, call, STORE, INDIRECT or
CALLOTHER effect; readonly non-volatile sources do not need that timing proof.
Volatile reads and pointer values or pointer-origin constants stay on typed
emission paths. Any other source printed by name must be a declared variable
(a named local or a linked symbol), never bare register storage. The pointer
test reads a def-facing type only for a written Varnode; an input or constant
is classified by its own type. A complete scalar range uses one typed compound-literal
evaluation for `__builtin_memcpy`; partial ranges use byte literals only when
their source reads are safe to reproduce at the store.

Explicit zero-offset PTRSUB field selections keep their union write-edge
resolution through cast fixup. Their output token is the selected member's
pointer type, rather than an unresolved parent or generic byte pointer. Logical
frame-object assertions use this path to keep a named incarnation visible at
each call. Scalar accesses through the synthetic backing continue through an
equal-sized one-field struct to the scalar member, so a pointer write uses
`backing.handle.value`, not an aggregate assignment.

Synthetic `stack_views_` unions and `stack_slice_` wrappers preserve exact extents
and displacements. When their byte layout differs from natural C alignment, the
printer adds a packed/aligned attribute matching the recovered storage; an
interior eight-byte view at offset four must not move to offset eight, nor grow a
twelve-byte backing object to sixteen. Ordinary declared composites are unchanged.

Read and definition type queries in C emission use Funcdata's facing accessors,
including numeric conversions, extensions, truncations and constant spelling.
The Varnode-only accessors cannot resolve union edges. Numeric int-to-float
conversion targets the float member, never the shared backing union. Storage
bitcasts also prefer that selected member over a whole-object declaration type.

**Preserved scalar prefixes.** A partial-register update can
leave `PIECE(SUBPIECE(source, low_size), low)` in the finished expression graph.
For a two-, four-, or eight-byte integer with a one-, two-, or four-byte
replacement, P9 renders this as
`(unsigned_result_type)source & high_mask | (unsigned_result_type)low & low_mask`
when the upper extraction is implied and covers exactly the original scalar's
unchanged prefix. P9 also accepts the equivalent zero-offset truncation of a
right shift by the number of replaced bits, which cast insertion can introduce.
The implementation is
`crates/unlace-emit/src/p9_emit/partialconcat.rs` and the
`PrintC::op_partial_concat_ir` renderer in `printc/`. Both masks matter: the
upper one removes replaced bits, and the lower one truncates arithmetic that C
promotes before evaluating. Casts to the unsigned result width keep the operation
on bit patterns, including when an operand has a signed type. The IR, signatures,
and evaluation of the lower expression are unchanged. Named upper values,
noninteger types, enums, widths above eight bytes and concatenations of unrelated
halves keep their existing rendering. The option defaults on for C output; off
restores the upstream CONCAT helper, and other output languages keep their own
rendering.

For scalar CAST storage transfers through a global array symbol, such as an
asserted byte array, the printed member access determines the scalar
representation. An exact scalar array piece retains its type. Any other piece
takes the type partial access prints it with (`partialaccess.rs`): the
value's own scalar type of that width, such as a float stored in half of a
`double` element, else the width-matched unknown scalar for a four- or
eight-byte access crossing byte elements or covering the whole array. Floating
transfers to and from that storage reinterpret bits rather than numerically
converting the value or attempting an array cast. This lookup uses the exact
global container and offset. When the type this lookup or the merged variable
declares for a transfer's input is unknown or a partial aggregate, as for a
value merged into a byte-array backing, it does not say whether the bits are a
pointer or a float; a pointer or float read-facing type of the input decides
instead (`bitcast.rs (storage_transfer)`). A pointer stored through
`*(void **)&storage[8]` and moved into a `double` therefore passes through the
unsigned word of its width and is reinterpreted, rather than printing the
invalid `(double)` conversion of a pointer. A `FLOAT_FLOAT2FLOAT` that writes such storage
directly keeps its numeric precision conversion, cast to the float of its output
width rather than to the unknown type of the storage, because partial access
prints that destination as a float.

Project C results retain declarations of named direct-call targets whose input
and output prototypes are both locked. The declarations use the ordinary C
declarator builder, including nested pointer types and variadic parameters.
Call-only type dependencies join the referenced type roots. Headers deduplicate
these declarations after type definitions and keep typedef collisions diagnostic.
A target that is itself one of the exported functions keeps only its own
prototype, so a whole-binary export declares each function once. Two differing
declarations of one target become a comment rather than conflicting externs.
A target whose return type is an array or function type is not declared,
because C cannot spell it (a 16-byte integer the type system holds as
`char[16]`). Unknown or partially inferred targets do not acquire invented
signatures.
The declarations survive worker serialization and streamed body removal, and
remain roots when pruning synthesized types. Capture is implemented in
`crates/unlace-emit/src/p9_emit/callprototypes.rs`.

With a live `callwide` verdict, a proved eight-byte result also needs a
declaration when its producer was not selected for export. The declaration
uses the actual call operands and finalized four-byte argument storage under
the same model, including calls whose recovered prototype store is empty. It
neither recovers nor regroups inputs. Canonical unknown eight-byte results use
the C speller's existing unsigned representation; ignored results obtain only
their proved width and physical pair. Unsupported storage, types or arity
withhold that function's C with an export error. Private typed contracts survive
workers and streamed body removal. A selected producer's exact definition may
resolve signed versus unsigned four-byte input words, preserving their ABI
bits; its output representation and arity must agree. External-only conflicts
remain errors. Streams may retain conflicting records, in order and within
fixed bounds, only for an exact producer in the complete preknown selection,
then validate against its actual definition. An absent or incompatible
definition fails the export. A conflicting definition or type-name collision
cannot silently remove a required wide declaration. Ordinary locked-declaration
conflicts retain the diagnostic behavior above. Capture remains after temporary
C rendering and before publication. The proof and bounded contract checks belong to
`crates/unlace-bandb-core/src/p4_calls/callwide.rs`.

Format-specific call arities are not declarations of the callee. When a call
has format-derived arguments, project declarations restore its parked formal
variadic signature. Call-only type roots are gathered only for project headers;
ordinary per-function type inventories retain their original scope.

Automatically admitted bounded-local-view backings use the same physical-version,
byte-projection and mutable-read timing checks as explicit `stackviews`.
Native write preservation is established before mapping; emission does not
resurrect hidden arithmetic or mark reconstructed COPYs as physical stores.
A surviving native persistent publication supplies its exact locked pointer
contract to the existing typed-member address binding, so a shared union address
is published as the declared pointee address at the original operation.

Project C exports use the exact global-scope function symbol's display name
for a successful definition and its header prototype when both spellings are
plain C identifiers (`crates/unlace-console/src/projectfunctionnames.rs`).
This aligns definitions with calls when debug information names a function
differently from its linker symbol. Analysis, selector aliases, and standalone
output retain their existing names. The original display is restored after
rendering. Namespaced and nonidentifier spellings are not guessed. A separate
optional emitted C name travels through worker records and survives stream
compaction, so the header checks every successful prototype record, including
streamed bodies whose text was released. Multiple entries claiming one C name
(duplicate static functions from separate translation units, or a PLT stub
beside the definition it reaches), or a function conflicting with a data or
typedef declaration, are listed in address-only header comments. They are not
fatal: the export still writes every artifact and keeps its exit status, and a
typedef collision keeps the commented-out prototype so the header itself still
parses. Source selection names and alias metadata retain their existing meaning.

Project C emission reserves global function names before rendering local symbols.
A colliding parameter or local receives a unique local spelling; parameter storage,
types, and lock flags are preserved, and the prototype and body use the same name.
This prevents a source-level parameter name from shadowing a function's emitted
linkage identifier. The change is local to the rendered function.

A statement LOAD rendered through a byte-copy helper copies directly into the
printed destination member’s scalar type when its width matches the access.
The helper must preserve the representation instead of numerically converting
an integer temporary into a float member (`printc/ (op_load_ir)`).
An `iteregion` assignment diamond whose arm is such a LOAD, with the destination
member and the helper's type disagreeing on float-ness, keeps its `if`/`else`
form so each arm stays a statement LOAD copying into the member's type
(`printc/ (converts_storage_load)`); a `?:` arm would convert numerically.
A STORE helper likewise initializes its compound literal with the rendered
source member’s same-width scalar type (`printc/ (op_store_ir)`), preserving
its bytes when propagated IR types disagree.

A same-width integer representation assigned to a declared pointer member needs
an explicit pointer cast in C. CAST statements are checked using the type their
result expression prints, rather than the input type, so a pointer-to-integer
cast cannot leave an integer expression assigned to a pointer field, and a
pointer-typed CAST assigned to an integer variable receives the integer cast
(`len = (long)(char *)&len[1];`) instead of a bare pointer. When the
variable's Symbol is a structure, array or union, that whole Symbol supplies the
member type, since the declaration representative covers only the field. A
scalar local or global keeps the type its declaration prints, which can differ
from its Symbol's scalar type (`pointerstorecast.rs (target)`).

## (unlace) Intel intrinsic names for AVX user-ops — `option avxintrinsics`, default on

**`crates/unlace-middle/src/substrate/avxintrin.rs (intrinsic)`,
called from `printc/ (op_callother_ir)`.** The x86 SLEIGH spec lifts most
AVX2, FMA and AVX-512 instructions to opaque user-ops named after the mnemonic
and its extension: `vpaddd_avx2`, `vfmadd132ps_fma`, `vaddps_avx512f`. When a
`CALLOTHER` prints in functional form, its name is looked up: a user-op whose
extension suffix is `avx`, `avx2`, `fma` or an `avx512*` subset, and whose
mnemonic has a mapping, prints as `_mm<W>_<op>_<type>`. `<W>` comes from the
result's size (16, 32 or 64 bytes gives "", "256" or "512"), or from the first
argument when the op has no result. The table covers:

- packed float arithmetic, logic, shuffles and blends (`_mm256_add_ps`,
  `_mm512_mul_pd`, `_mm256_andnot_ps`);
- packed integer arithmetic, saturating and unsigned forms, compares, shifts,
  min/max, averages, packs, unpacks and permutes (`_mm256_adds_epu8`,
  `_mm256_max_epu8`, `_mm256_cmpgt_epi32`, `_mm256_permutevar8x32_epi32`);
- the AVX-512 VNNI, IFMA and popcount forms `vpopcnt{b,w,d,q}`, `vpdpbusd(s)`,
  `vpdpwssd(s)` and `vpmadd52{l,h}uq`, which the spec tags `_avx512` or
  `_avxifma` (`_mm512_popcnt_epi8`, `_mm256_dpbusd_epi32`, `_mm512_madd52lo_epu64`);
- the bitwise forms on the whole register (`_mm256_and_si256`);
- the AVX-512CD and AVX-512F/VL forms `vplzcnt{d,q}`, `vpconflict{d,q}` and
  `vpternlog{d,q}` (`_mm512_lzcnt_epi64`, `_mm_conflict_epi32`,
  `_mm256_ternarylogic_epi64`). Ternary logic keeps its immediate as the
  fourth argument, and its masked forms take the merge source first, as the
  Intel `_mm512_mask_ternarylogic_epi32(src, k, a, b, c, imm)` does.

The AES, carry-less multiply, GFNI, VBMI multishift and SHA families are named
the same way: `vaesenc_vaes` → `_mm256_aesenc_epi128` (the 128-bit form keeps
the AES-NI name `_mm_aesenc_si128`), `vpclmulqdq` → `_mm512_clmulepi64_epi128`,
`vgf2p8affineqb_avx512f` → `_mm512_gf2p8affine_epi64_epi8` (data first, matrix
second, immediate last, as Intel's `(x, A, b)`), `vpmultishiftqb_avx512_vbmi` →
`_mm512_multishift_epi64_epi8`, and the legacy SSE SHA forms `sha256rnds2_sha` →
`_mm_sha256rnds2_epu32` (16-byte results only). The VNNI, IFMA, BITALG and
VPOPCNTDQ forms are tagged `_avx512_vnni`, `_avx512_ifma`, `_avx512_bitalg` and
`_avx512_vpopcntdq` in the spec, and the name split reads that tag whole; before
this the earlier `_avx512` arms never matched those names.

The element-pair conversions are named from the element pair, as IDA 9.5's
avxlifter names them (`vpmovsxbw` → `_mm256_cvtepi8_epi16`, `vpmovzxdq` →
`_mm256_cvtepu32_epi64`; the width comes from the result). The truncating and
saturating narrowings take their width from the source operand, not the result:
the AVX-512F and AVX-512BW forms always read a 512-bit source
(`vpmovdb_avx512f` → `_mm512_cvtepi32_epi8`, `vpmovusdw` →
`_mm512_cvtusepi32_epi16`), and the VL forms read a 128- or 256-bit source under
one SLEIGH name, so the printer passes the widest input's size (`intrinsic_sized`)
and they print as `_mm_cvtepi32_epi8` (xmm source) or `_mm256_cvtepi32_epi8`
(ymm source). The VL mask forms take the same prefix. The masked register forms of
`vcompresspd` and `vcompressps` (AVX-512F and VL) print as `_mm<W>_mask_compress_<ty>`:
the SLEIGH call passes the merge base, the mask and the source, so the order is
`(src, k, a)`. Under `{z}` the merge base is zero, so the zeroing form prints with a
zero `src` argument. The store forms keep the raw name, because they share the SLEIGH
name with two operands. The same-width float conversions (`vcvtdq2ps` → `_mm256_cvtepi32_ps`,
`vcvtps2dq` → `_mm256_cvtps_epi32`, `vcvttps2dq` → `_mm256_cvttps_epi32`, AVX and
AVX2, 128 and 256 bits) are named. Their input and result differ in element
kind, so the input kind comes from a second table (`vector_userop_in_kinds`), and
the input operand takes that kind while the result keeps the user-op's kind. The
mixed-width float conversions (`vcvtpd2ps`, `vcvtps2pd`, `vcvtdq2pd`, `vcvtpd2dq`) are
named too. Their prefix is the wider of the source and the result (`vcvtpd2ps` from
a ymm source is `_mm256_cvtpd_ps`, into an xmm `_mm_cvtpd_ps`), so the printer
passes both sizes (`intrinsic_sized`). The kind table is still built at one size, but
the kind does not depend on width, and each operand's type comes from its own size.
The `vcvttpd2dq` form is not in the AVX SLEIGH spec and stays unnamed.

The FMA family is the one place where the argument order changes. SLEIGH passes
the instruction's operands `(a, b, c)` in encoding order, and the form number
says which product is formed: `132` is `a*c + b`, `213` is `b*a + c` and `231`
is `b*c + a`. `_mm<W>_f<kind>_<ty>(x, y, z)` is `x*y + z`, so the arguments
print as `(a, c, b)`, `(b, a, c)` and `(b, c, a)`. Scalar forms (`ss`, `sd`) keep
the 128-bit `_mm_` prefix. IDA 9.5's avxlifter builds its names from the same
pattern (avxlifter.so 0x1c1a0) and reorders FMA operands the same way
(0x1f660). A user-op with no mapping keeps its SLEIGH name. The rename is
display only: the IR keeps the user-op, so every rule that keys on its index
is unaffected. Changes 0/675 datatest assertions; the stage test
`gh9184-x86-fma-ymm256.xml` now accepts either spelling of its FMA sanity
check. Pinned by `tests/stages/avxintrinsics.toml`.

The legacy (non-VEX) SSE instructions the spec lifts to user-ops carry the bare
mnemonic, with no extension suffix: `divps`, `maxpd`, `sqrtps`, `movmskps`,
`packsswb`, `paddusb`, `pmaddwd`, `pshufhw`, `roundps`, `blendvps`, `dpps` and
the rest of `avxintrin.rs (legacy_sse)`. Each prints as its 128-bit intrinsic
(`_mm_div_ps`, `_mm_movemask_ps`, `_mm_subs_epu8`, `_mm_madd_epi16`), as IDA
9.5 prints them. The spec passes the destination register first in the unary
and immediate forms (`XmmReg1 = sqrtps(XmmReg1, XmmReg2)`,
`Reg32 = movmskps(Reg32, XmmReg2)`, `pshufhw(XmmReg1, src, imm8)`), though the
instruction does not read it, so the intrinsic drops that argument:
`_mm_sqrt_ps(src)`, `_mm_movemask_ps(src)`, `_mm_shufflehi_epi16(src, imm8)`.
The MMX forms of the same mnemonics (an 8-byte result) name other intrinsics
(`_mm_madd_pi16`) and keep their SLEIGH name, as do the scalar rounds, which
read a 4- or 8-byte memory operand. Without the rename, a recompiled body
called `divps` or `movmskps`, which no header declares. `psllw` and `psraw`
shift by a register or memory count (`_mm_sll_epi16`, `_mm_sra_epi16`) or by
an immediate, which the spec passes as an 8-byte constant and the intrinsic
takes as its constant count (`_mm_slli_epi16(x, 3)`, `_mm_srai_epi16`). The
spec writes `pavgb` and `pavgw` lane by lane (`XmmReg1[0,8] =
pavgb(XmmReg1[0,8], XmmReg2[0,8])`, sixteen or eight calls), so lanefuse
(`lanefuse.rs (fuse_userop_lanes)`) first rebuilds an instruction whose calls of
one user-op cover the 16 bytes of one register, lane after lane, from matching
slices of the same two sources, into one call on the whole registers, which
then prints as `_mm_avg_epu8` or `_mm_avg_epu16`. A lone 1- or 2-byte lane
and the MMX forms (8 bytes in all) keep the SLEIGH name.

Not done (the rest of IDA's avxlifter): compress (the spec's compress call omits the source vector), gather and
scatter (the spec's calls omit the base address and scale), BF16 (`vdpbf16ps`
omits the accumulator, and the bf16 vector type is not modelled), scalar FP16,
the float16 conversions (`vcvtph2ps` and `vcvtps2ph`, whose source and result
differ in element kind), and the float permutes (`vpermt2ps`, `vpermi2pd`, which
would mistype the integer index operand). The k-mask ops are not user-ops: they
lift to inline p-code, so there is no call to name. Expand (`vexpand*`,
`vpexpand*`) is named from its unmasked form; the masked form keeps the SLEIGH
name. The two-table permutes (`vpermt2*`, `vpermi2*`) name the integer forms
(`_mm512_permutex2var_epi32`), and a merge-masked `vpermi2` keeps its SLEIGH
name. FP16 packed arithmetic (`vaddph` → `_mm512_add_ph`) uses element kind
`h` (`__m512h`). vector datatypes (`__m256`), re-fusing
the per-lane SLEIGH bodies of VEX float ops into one vector op, folding
AVX-512 `conditionalAssign` mask chains into `_mask_`/`_maskz_` forms, and a
vector-register calling convention. A trial cspec with `YMM0`-`YMM7` input
entries recovers the second and third `__m256` arguments, but the first one and
the result stay hidden, because a VEX write zero-extends into `ZMM0` and the
heritage reads `ZMM0` whole.

**Post-increment** (`postinc`, default on, C output only; unlace;
`crates/unlace-emit/src/p9_emit/postinc.rs (ActionPostIncrement)`,
run after the final structure): an in-place pointer step `p = p + c` (an
`INT_ADD` of a constant `c`, or a `PTRADD` of one element of `c` bytes, whose
output and first input are the same variable) prints nothing, and the LOAD or
STORE before it prints its pointer as `p++` (`PrintC::push_post_increment`,
token `POST_INCREMENT`, a postfix like the call parentheses), when the stepped
value is read by exactly that LOAD or STORE besides the step, the access is
`c` bytes and `p` points to `c`-byte elements (so `p++` steps the same bytes),
the access is not a stack byte copy, and the statement holding the access is
the one printed right before the step in the same block. `v = *p; p = &p[1];`
prints `v = *p++;`, `*d = c; d = &d[1];` prints `*d++ = c;`. Lua 5.4 x86-64:
4 folds (`v2 = *envp++;` in `__init_libc`), ld.so 5; a step that goes through
a copy the loop also compares (`v2 = &a0[1]; v1 += *a0; a0 = v2;`) is left.

### Rust signed primitive operations

Rust represents core signed text storage with unsigned integer types so recovered
bytes remain ordinary storage. Recovered unsigned primitives can also feed signed machine operations when
prototype constraints keep their storage unsigned. At signed less-than, less-or-equal, and arithmetic
right-shift operations, `rustsigned.rs` reinterprets that storage through the
signed integer of the same width before applying the operator; the IR opcode
defines signed interpretation even when the recovered input type is unsigned. Comparisons retain
their boolean result; a shift converts its result back to the declared storage
type when necessary. This preserves negative ordering and sign-bit propagation
without changing declarations or shift counts. Unsigned constants retain an
inner cast to their storage width so Rust does not infer an overflowing signed
literal before reinterpreting its bits. Each operand is emitted once.
An in-place assignment is expanded when its unsigned storage cannot itself
perform the required signed operation.

The plan requires core integer inputs with exact matching operation widths,
and activates when a numeric operand has unsigned or signed text storage, or a
signed shift must restore unsigned result storage even when its input already
prints with the correct signed type. Non-core aliases,
pointers, floats, unsupported widths and unrelated operators retain their existing
emission. Shift outputs must be core integer storage of the same width. Explicit
cast suppression still suppresses these conversions. Unsigned comparisons and
logical shifts, and output languages other than Rust, are unchanged.

### Rust integer assignment and arithmetic conversions

Rust requires explicit conversions between signed and unsigned primitive integers
of the same width. `rustintegers.rs` applies those conversions to returns,
COPY assignments, and the operands of addition, subtraction, multiplication,
and bitwise AND, OR and XOR. Named values use their printed local or recovered
variable type; implied expressions use their read-facing type. A binary
operation uses its output's printed storage type. An in-place assignment is
expanded when its operands need these conversions. Each operand remains a
single expression evaluation.

The conversion preserves the integer's bit pattern at widths 1, 2, 4 and 8 bytes.
Core text types follow Rust's unsigned byte spelling. Constant conversions first
establish their source integer width, avoiding an out-of-range inferred literal.
Before a same-width explicit cast or a new conversion around a context-dependent
implied integer expression, the emitter
establishes its source width with `::core::convert::identity::<T>`. This keeps an
unsuffixed literal in a shift such as `1 << n` from falling back to `i32` after
the outer cast removes its surrounding type context. A bounded walk follows the
value operand of shifts/unary operations and both operands of integer binary
operations; named values and explicitly typed operations already establish their
types. An exhausted walk declines the conversion. The identity evaluates its
operand once and preserves its value.
Rust casts also retain parentheses when the next printed token is an angle
comparison or shift after an enclosing right-hand arithmetic expression. The
emitter walks those pending expressions until a printed token or closing
delimiter ends the boundary, so `a + (b as u64) < c` cannot be parsed as generic
arguments. This applies to existing Rust casts as well as newly added ones.
The helper declines mismatched widths, enums, noninteger values and aggregates;
it does not infer aggregate layout or repair memory STORE widths. Cosmetic cast
suppression disables these conversions. C and Go emission are unchanged.

### Rust wrapping arithmetic

`rustwrapping.rs` prints integer addition, subtraction, multiplication,
and two's-complement negation as the Rust primitive's wrapping operation. The
operation uses the exact p-code width and its output's printed signedness at
1, 2, 4, 8, or 16 bytes. Constants are interpreted in that width and signedness,
and other operands are converted to the result's primitive type if needed.
The arguments retain their p-code order and each is evaluated once. In-place
forms expand to ordinary assignments with the wrapping expression as their
right-hand side. These operations have the same result with Rust overflow
checks enabled or disabled. Recovered branches that check overflow or call a
panic routine still print separately.

The wrapping path requires primitive integer operands and matching widths.
It preserves the existing forms for pointer, aggregate, or unsupported
operations, for cosmetic cast suppression, and for other output languages.

### Rust Boolean conversions

`rustboolcast.rs` renders a primitive byte consumed as a Boolean as
`value != 0`, because Rust does not permit an integer `as bool` cast. The same
conversion serves explicit casts, COPY assignments, returns and typed STORE
values. It uses the printed source type and requires a one-byte integer value
and a one-byte Boolean destination. Enum values, nonintegers and inconsistent
storage widths retain their existing handling. An implied call must have a
compatible byte result in its call prototype or the verified scalar call-result
conversion described below. Wider results must retain their
separate narrowing operation: a byte extracted from a callback result becomes
`callback() as u8 != 0`, not a comparison of the complete result. The expression
also replaces the outer Boolean cast when the `boolbyte` SUBPIECE path inserts
an intermediate unsigned-byte cast. Rust retains the intermediate cast even
when the upper bits are proven zero, so both truncation forms yield a valid
Boolean expression. The source is evaluated once, and the normal
operator stack preserves surrounding Boolean and arithmetic precedence.
Cosmetic cast suppression disables the conversion.
C and Go emission are unchanged.

An implied integer expression composed of untyped literals retains its byte
context through `::core::convert::identity::<u8>` or `::<i8>` before comparison.
For example, `!0xff` must stay an unsigned byte with value zero rather than
becoming an inferred `i32` with a nonzero value. The same bounded context walk
used by integer conversions decides whether the annotation is needed.

An implied bitwise expression can still render as Boolean when a merged local's
printed type is Boolean but its individual p-code value has an integer type.
Before inserting the comparison, a bounded walk recognizes Boolean operands of
`&`, `|`, `^` and logical negation, including comparison results and calls with a
known Boolean result. Such expressions retain their Boolean identity cast instead of
acquiring the invalid comparison `bool != 0`. Named leaves use their printed
type; byte storage alone is insufficient evidence. Unknown leaves, integer
constants, byte complements and enum types do not establish a Boolean expression.
The walk checks at most eight levels and preserves the original operators, so eager bitwise
operands remain eager and callbacks are neither duplicated nor short-circuited.

Native validation compiles complete emitted C and Rust functions under the same
asserted Boolean prototypes. Every byte value, signed-byte interpretation,
masked value and low-byte callback result agrees, including nonzero upper words
with a zero low byte. Callback counters check single evaluation. These checks
validate the asserted source-type conversion; they do not execute an original
function with a potentially noncanonical machine Boolean representation.
Additional loop probes check merged Boolean locals at assignments, returns and
stores, with independent result formulas, ordered callback traces and adjacent
store canaries at both optimization levels zero and two.

### Go floating-point NaN tests

The Go emitter renders a p-code NaN test on a proven `float64` as
`math.IsNaN(x)`. For `float32` it emits `math.IsNaN(float64(x))` because
widening preserves whether the operand is NaN. Both forms evaluate their
operand once. The printer uses the operand's emitted type and requires its
width to match the p-code input. Values outside these two widths or without
a proven floating-point type retain the generic operation spelling.

### Narrow recovered scalar call results

`callresult.rs` makes the conversion explicit when a Go or Rust caller keeps
the low part of a wider integer returned by an already-decompiled callee.
The callee's recorded return statement describes the emitted function's type
and storage, even when the caller's unlocked output prototype is still void.
The emitter reads that statement from the caller's analysis snapshot, including
statements withdrawn from type inference. It does not change the inference rule
that requires identical return storage and width before propagating a type.
When no return-type statement exists, the emitter can use the computed return
recorded with callee-first parameter recovery under `passthrough`. This includes
untyped scalar returns that print as integers, such as an identity function's
eight-byte result. The storage-only result record is insufficient: the return
must have a recorded type and be computed on every live return path.

The source and target must be primitive integers of 1, 2, 4 or 8 bytes, with a
strictly smaller target. The target uses its printed local type. Both types must
match their recorded storage widths, and the target must occupy the exact low
slice of the source in the same byte-addressed processor space. Big-endian
storage places that slice at the source's end. Overflowing ranges, other spaces,
enums, pointers, floats and aggregates are excluded. A nonvoid call prototype
must agree with the recorded source type. Locked prototypes keep their existing
cast handling, and recursive calls cannot use a prior statement about their own
function. Aggregate result adapters and Rust formatting calls keep their
specialized rendering.

A one-byte Boolean destination first narrows the call result to an unsigned
byte and then compares that byte with zero. This preserves a false result for
nonzero upper bytes with a zero low byte. The call is evaluated once. Numeric
destinations use Rust's `as` or Go's typed conversion, preserving the retained
bits and target signedness. C emission is unchanged; Rust cosmetic cast
suppression bypasses the conversion, while Go retains its required conversions.

Native checks compile complete emitted callees and callers with signed and
unsigned 8-, 16- and 32-bit destinations, Boolean results and full-width
forwarding. Typed and untyped callee returns are both covered. The CLI test
requests `protoorder types` explicitly because its function selection is
filtered; an ordinary whole-program callee-first run already records this
metadata. Console-only decompilation without recorded returns is a negative
control, and asserted callee prototypes retain their existing conversion path.

### Integer arguments at recovered call boundaries

`callargextend.rs` makes primitive Go and Rust arguments agree with an
already-decompiled callee's parameter type. A direct call must have final input
storage for each argument, and the parameter's position and storage address must
match the recorded callee input. Its type must occupy the recorded parameter
width. Same-width arguments receive an explicit signedness conversion when their
printed type differs from the callee's type. Rust also applies this conversion
when the call already has a parameter prototype.
When the printed argument already matches the recorded callee, it is retained
without applying a conflicting unlocked call-site type guess.

Subvariable flow may remove a zero extension from a call input. If the callee
still prints a wider parameter, the emitter restores that extension only when
the call retains a zero-extension marker matching the argument slot, retained
width and current argument count. It first converts the value to an unsigned
integer of the retained width, then to the callee's wider integer type. This
keeps a negative signed low word from being sign-extended. A constant instead
prints its masked, nonnegative low bits, which fit either wider signedness.
Expressions are evaluated once. Without the marker, widening follows the
existing expression and prototype paths, preserving genuine sign extension.

Both types must be primitive integers of 1, 2, 4 or 8 bytes. Enums, pointers,
Booleans, floats, aggregates, narrowing contracts, recursive calls and indirect
calls do not use a recovered parameter snapshot here. The storage range must
fit in a byte-addressed processor space. A locked parameter or closed locked
prototype takes precedence over a recovered snapshot. Missing or stale storage
and extension evidence leave existing rendering in control. C output is
unchanged, and Rust's cosmetic cast suppression retains its existing behavior.

Complete emitted C, Go and Rust callers and their unmodified recovered callees
are checked against independent bit-mask and sign-extension formulas. The
fixture covers byte, halfword and word inputs, signed low words, signed wider
parameters, full-width forwarding, and eight-byte stores with adjacent canaries.
Filtered CLI tests explicitly request `protoorder types` to collect the callee
contracts. Console tests without that snapshot exercise the ordinary prototype
path; they do not stand in for the positive recovered-callee checks.

### Rust machine-operation names

A functional `CALLOTHER` names the architecture's machine operation. When Rust
output encounters a strict or reserved keyword such as x86 `in`, AVR `break`, or
MIPS `yield`, `rustuserop.rs` supplies the raw-identifier prefix `r#`. This
preserves the operation's identifier and arguments while preventing Rust from
parsing it as a control-flow construct or rejecting it as a keyword. The
keyword set includes edition-specific reserved words. Valid ASCII identifiers,
including weak keywords, keep their spelling.

Rust renders a non-ASCII or invalid name, including a name with punctuation or
one of `_`, `crate`, `self`, `Self`, and `super`, as
`__unlace_userop_<index>_<stem>`. Non-ASCII names use this indexed ASCII spelling
because Rust normalizes identifiers to NFC: distinct user-operation labels
with equivalent normalized spellings must still identify distinct operations.
The existing selector supplies that identity without a normalization dependency.
The operation index is hexadecimal. The stem maps characters outside ASCII
letters and digits to underscores and keeps up to 64 characters. Missing and
empty names use only the index. A selector that exceeds the table's index
width keeps its full value in that fallback. Each generated name identifies
its operation even when two source names produce the same stem. A table name
starting with `__unlace_userop_` is also rewritten to keep generated names
distinct. The existing ACLE spelling takes precedence for a resolved intrinsic.
Arguments keep their original order. Callers may bind these opaque
operations to external implementations. C, Go and the special non-call display
modes retain their existing rendering.

### AArch64 ACLE intrinsics (`acleintrinsics`)

**(unlace) `option acleintrinsics on|off`, default on, AArch64 only,
`crates/unlace-emit/src/p9_emit/acleintrinsics.rs
(intrinsic)`; Unlace #1626.** A functional `CALLOTHER` prints under the name
its SLEIGH spec gave the user op, which describes the instruction:
`DataMemoryBarrier(2,3)`, `WaitForInterrupt()`. The source called an
intrinsic of `<arm_acle.h>`, `__dmb(11)` or `__wfi()`. `op_callother_ir`
asks `intrinsic` first, and when it answers prints that name and argument
list instead. The rewrite is keyed on the user-op name, applies only to an
`AARCH64:` language, and changes only the spelling of the call: the op, its
operands and their expressions are the ones the user-op name would print.

| user op | prints as |
|---|---|
| `DataMemoryBarrier(domain, types)` | `__dmb(domain << 2 \| types)` |
| `DataSynchronizationBarrier(domain, types, 0)` | `__dsb(domain << 2 \| types)` |
| `InstructionSynchronizationBarrier()` | `__isb(CRm)` |
| `WaitForInterrupt()`, `WaitForEvent()` | `__wfi()`, `__wfe()` |
| `Yield()`, `SendEvent()`, `SendEventLocally()` | `__yield()`, `__sev()`, `__sevl()` |
| `RandomizePtrTag_Exclude(p, mask)` | `__arm_mte_create_random_tag(p, mask)` |
| `AddPtrTag(p, k)` | `__arm_mte_increment_tag(p, k)` |
| `ExcludePtrTag(p, mask)` | `__arm_mte_exclude_tag(p, mask)` |
| `LoadPtrTag(p, p)` | `__arm_mte_get_tag(p)` |
| `StorePtrTag(p, p)` | `__arm_mte_set_tag(p)` |

The spec splits a barrier's 4-bit `CRm` field into a two-bit domain and a
two-bit type operand; the intrinsic takes the field, so the two constants
recombine and print in decimal, the way the source wrote them. `isb`'s user
op carries no operand, so its `CRm` is read from the instruction's encoding
at the op's address; when the bytes cannot be read the SLEIGH name stays. A
`dsb` with the `nXS` qualifier, the timed `wfet`/`wfit` forms, and every
operand count other than the one listed keep their names, since no
intrinsic has that meaning.

`__arm_mte_get_tag(p)` and `__arm_mte_set_tag(p)` load or store the tag of
the granule `p` itself points to. `ldg x1, [x0]` and `stg x1, [x0]` name a
different granule and have no ACLE spelling, so the rewrite applies only when
the pointer operand and the address operand are the same value: one varnode,
or two results of the same address arithmetic (`COPY`, `CAST`, `INT_ADD`,
`PTRSUB`, `PTRADD`) over equal inputs, two levels deep, which is how two
reads of one frame address arrive. Otherwise the call prints as
`LoadPtrTag(p, address)` or `StorePtrTag(address, p)`. `st2g x0, [x0]`
therefore prints `__arm_mte_set_tag(a0);` for its first granule and
`StorePtrTag(a0 + 0x10,a0);` for its second. The memory-tagging user ops
exist only when the same option has set the `ShowMemTag` context (chapter
02). `off` restores the SLEIGH names and the tag-free lift. Pinned by
`tests/stages/acleintrinsics.toml`.

### Barrier and sync intrinsics (`barrierintrinsics`)

**(unlace) `option barrierintrinsics on|off`, default `off`,
`crates/unlace-emit/src/p9_emit/barrierintrinsics.rs`.** SLEIGH lifts `sync L` as
`sync(tmp)` with `tmp = L`, and `isync` as `instructionSynchronize()`. With the option on, a
`sync` whose operand is the constant 0, 1 or 2 prints as `__sync()`, `__lwsync()` or
`__ptesync()`, and `instructionSynchronize()` prints as `__isync()`. The operand may be the
constant itself or the result of one COPY from it; any other operand keeps the SLEIGH name. The
rewrite is keyed on the user-op name and is tried after `acleintrinsics`, so on an AArch64 image
it has no effect. On MIPS, `SYNC(stype)` prints as `_sync(stype)`; on RISC-V,
`sfence.vma rs1,rs2` prints as `_sfence(rs1, rs2)`. The operands stay as arguments in both
cases. MIPS `synci` now lifts to a user op `synciCache(addr)` (the spec change in
`mips32Instructions.sinc`, default output gains this call in every mode), which prints as
`_synci(addr)`. RISC-V `fence pred,succ` now passes its predecessor and successor sets, so a
full fence (`rw,rw` or `iorw,iorw`) prints as `atomic_thread_fence()`. With the option off the
RISC-V fence keeps its `fence()` spelling and drops those operands, so only the MIPS `synci`
call changes default output. Other fences keep the generic spelling when on. Only the
spelling of the call changes, not the flow.

### Rust formatting macros

The option `rustfmt` (`off|on|all`, default `on`) decides which verified Rust
formatting runtime calls render as the source macros that produced them, using
the mode in `crates/unlace-emit/src/p9_emit/rustfmt.rs`. Every
recovery in the sections below belongs to one of its values and acts only in
Rust output on a rustc-built image. `on` runs the literal, primitive-argument,
static-specification, `format!` String, `panic!`, piece-array and
string-argument recoveries, which share their template, descriptor and
formatter proofs. `all` adds the String and Stdout `write!`/`writeln!` writers;
they stay out of `on` and out of every preset for speed, because neither
cleared its speed study. `off` keeps every runtime call with its encoded
`fmt::Arguments` words and descriptor setup.

### Literal Rust print macros

Under `rustfmt on`,
`crates/unlace-emit/src/p9_emit/rustfmtliteral.rs` renders
literal-only `std::io::stdio::_print` and `_eprint` calls as Rust print macros.
It changes only Rust output and requires the detected Rust language, an
unambiguous stable 1.93.0 or 1.93.1 compiler version, and a 64-bit little-endian data space.
The loader obtains the version from ELF `.comment` records through
`crates/unlace-analysis/src/analyzers/sourcelang/rustversion.rs`.
Absent, malformed, prerelease or conflicting Rust records provide no version;
a forced source-language option cannot manufacture version evidence.

A resolved sink may store its name as a qualified string or as a leaf name plus
namespace. A leaf `_print`/`_eprint` qualifies only at the exact symbol entry and
with the complete `std::io::stdio` scope. Missing, extra or unrelated namespaces
keep the runtime call, including when resolution follows a relocated GOT slot.

The call must have exactly two constant machine-word arguments and no result.
In this compiler layout the second word's low bit distinguishes a literal from
a formatting template: odd means `(byte_length << 1) | 1`. The first word must
be nonnull, and every byte of the bounded (at most 4096-byte) string must be
readonly, nonvolatile, mapped and valid UTF-8. An empty string needs no read.
Even tags, nonconstant arguments and mismatched sink names keep the runtime call.
This checks the IR and loader bytes; it does not rewrite output text.

A final LF selects `println!` or `eprintln!` and removes exactly that one byte
from the argument. All other bytes, including a preceding CR, are retained.
Rust string escaping protects controls, quotes and backslashes; doubled braces
preserve literal formatting semantics. No arguments or side effects are dropped.
This literal reader does not decode placeholder templates; the sections below
recover them. `rustfmt off` restores both encoded runtime arguments.

### Primitive Rust print arguments

Under `rustfmt on`,
`crates/unlace-emit/src/p9_emit/rustfmtargs.rs` handles the placeholder
representation at the same verified Rust 1.93.0/1.93.1 stdout/stderr sinks.
It requires Rust output, a 64-bit little-endian data space, exactly two runtime
arguments, no return value and a nonnull constant template pointer. Sink identity
may be a fully qualified call name or the exact function symbol with its
`std::io::stdio` namespace chain; an unqualified spelling alone is insufficient. Every consumed
template byte is mapped, readonly and nonvolatile. A bounded decoder accepts UTF-8
literal pieces and default placeholders, including explicit argument indices.
It limits input to 4096 bytes, 128 pieces and 16 referenced arguments. Missing
terminators, unsupported formatting flags and gaps in the referenced indices
preserve the runtime call.

The second word must identify a naturally aligned local stack descriptor array.
Only pre-call inputs of stack INDIRECT effects associated with this exact call
provide descriptor cells. Overlapping, missing or duplicate cells reject the
whole candidate. Formatter pointers must resolve through bounded pure operations
to an unambiguous primitive integer Display identity retained from full object
symbols, before trait qualifiers are removed for display names. A normalized
`fmt` name cannot distinguish Display, Debug or exponent formatting and is never
used as evidence. Conflicting symbol aliases also disqualify a callback.

Each value pointer must resolve through pure operations to an aligned local stack
address. The macro borrows a dereference cast to the formatter's integer type,
preserving width and signedness without substituting a later memory version.
Literal escaping doubles braces and retains all controls; exactly one final LF
selects an `ln` macro. Explicit indices preserve repeated-argument order. All
original setup statements and IR remain intact, and C output is unchanged.
Generic reference formatters and specialized sinks remain explicit. Other
integer traits and width/precision are decoded by the extension below.

### Static Rust integer format specifications

The same `rustfmt on` recovery extends primitive arguments through
`crates/unlace-emit/src/p9_emit/rustfmtflags.rs`. The same version,
language, memory, stack descriptor and exact sink requirements apply. Full object
symbols establish both integer width/signedness and Display, Debug, LowerHex,
UpperHex, Octal, Binary, LowerExp or UpperExp trait identity. Only exact standard
library paths for 8-, 16-, 32- and 64-bit integers qualify. Pointer-sized integer
aliases may share their corresponding 64-bit formatter; different types or traits
and unknown aliases invalidate the address. Generic formatter types are not inferred. The loader indexes only candidate formatter addresses, then checks every symbol against those candidates; unknown aliases before or after a recognized name still invalidate the address.

The bounded template decoder accepts static flags, width and precision before an
optional explicit argument index. Dynamic count headers are refused before reading
their fields. Width and precision values must agree with their enable bits: the
runtime copies encoded values without enabling them. Enabled fields omitted from
the template have value zero. Width zero without zero-padding is refused because
the corresponding source spelling would turn on zero-padding. Invalid Unicode
fill, brace fill, a reserved high bit, conflicting signs or debug-hex modes, and
non-space fill without explicit alignment also preserve the runtime call.

Rendering retains alignment, fill, sign, alternate form, zero-padding, width and
precision, followed by the verified trait suffix. Debug hexadecimal flags require
a Debug callback. Fill characters are escaped for the surrounding Rust string;
literal braces and repeated argument indices retain their existing treatment.
Every consumer of the primitive-argument proofs (print, `format!`, `panic!` and
the writers) decodes these specifications. Floating-point, pointer and generic
formatters, dynamic counts and specialized sinks remain explicit. No IR, descriptor setup or C output changes.

### Rust format String initialization

Under `rustfmt on`,
`crates/unlace-emit/src/p9_emit/rustfmtresult.rs` recognizes only
`alloc::fmt::format::format_inner` at the existing direct-call rendering hook.
The name must be fully qualified or resolve to the exact entry with the complete
`alloc::fmt::format` namespace. The call has a hidden destination, template and
argument-array input, and no output varnode. It reuses the primitive-argument
version, language, endian, readonly-template, same-call descriptor and integer
formatter proofs, including static format specifications.

The destination is a word-sized integer/unknown or pointer value that resolves
through bounded pure copies/casts to a non-spacebase entry input. Constants,
computed pointers, local destinations and incompatible types are refused. A
local output buffer may still be split across several primitive declarations;
it is not rendered as a String write until its complete allocation is recovered. An
entry value is interpreted as an output pointer according to the verified sink's
ABI; its dynamic address is not guessed from a type name.

The renderer uses `std::ptr::write(destination as *mut std::string::String,
format!(...))`, with a raw-pointer bridge for pointer/reference expressions.
This initializes the caller's storage without dropping its previous contents,
as the original hidden-result call does. Format literals retain terminal LF;
there is no println-style newline removal. Descriptor setup, surrounding IR,
existing returns and function signatures remain intact. It does not
recover generic wrappers, indirect calls, call-return values, unsupported
formatters or other layouts, and it does not change C output.

### Rust panic messages

Under `rustfmt on`,
`crates/unlace-emit/src/p9_emit/rustfmtpanic.rs` renders verified
`core::panicking::panic_fmt` calls as `panic!`. The source language must be Rust,
the output must be Rust, and the compiler record must identify stable Rust 1.93.0
or 1.93.1 on a little-endian 64-bit data space. A direct call must have exactly
three runtime arguments and no output. The name is either fully qualified or
resolves to the exact function entry in the complete `core::panicking` scope.
The call prototype must be non-returning, or its basic block must end in the
artificial no-return halt attached to the same machine instruction. This accepts
the existing flow proof when its fact is stored separately from the call prototype.

The third argument is the hidden `track_caller` location. A bounded pure
constant-expression walk must recover a nonnull address, and all 24 bytes of the
location record must be mapped and nonvolatile. Its contents are not interpreted:
normal PIE images place this record in relocation-backed data, and its original
file and line are not part of the recovered message. Dynamic caller locations
remain explicit. The macro displays a source-level panic; recompiling it naturally
uses the recovered source's location rather than the original binary's file and
line. No original-location or backtrace equivalence is claimed.

The first two arguments use the existing verified `fmt::Arguments` layout.
Literal-only messages share the bounded readonly UTF-8 byte reader of the
literal print recovery. Braces are doubled and controls are escaped; every
terminal newline is retained. Primitive integer messages reuse the
primitive-argument recovery's same-call descriptor cells, aligned local value
pointers, exact formatter identities and static format specifications.
Unsupported callbacks, templates, versions,
call shapes or location records retain the runtime call.

The change is confined to rendering the call expression. All descriptor setup,
IR, declarations, existing returns and no-return control flow remain intact.
It does not recover generic arguments, other panic entry points, indirect calls
or earlier formatting layouts, and it does not change C or Go output.

## Verified Rust piece-array printing

`unlace_rustfmtpieces` extends source printing to the pre-template
`fmt::Arguments` representation. Under `rustfmt on` it accepts
x86-64 little-endian ELF executables from stable Rust 1.89.0 and 1.90.0 and
nightly 1.89.0 `bf64d66bd` dated 2025-05-21. Compiler comments must identify one
unambiguous supported build; other nightly commits, missing metadata and mixed
versions do not qualify. The stable-version fact used by the 1.93 template
readers retains its existing meaning.

An exact `_print` or `_eprint` identity, including exact namespace resolution,
must have one runtime argument and no result. Its argument must point to an
aligned stack descriptor. The call's non-creation INDIRECT effects must supply
five distinct complete words: piece pointer/count, argument pointer/count, and
a null optional-format pointer. The inactive optional-format length is not
read. Missing, overlapping, dynamic or ambiguous cells prevent recovery.
There may be at most sixteen arguments, and the piece count must equal that
count or exceed it by one. Every table span and string span must be mapped,
immutable and nonvolatile; all strings must be UTF-8 and total at most 4096
bytes. Null pointers and overflowed spans are rejected.

The loader records the supported image's RELRO extent for this renderer only.
The upper bound is rounded down to a complete 4096-byte page, while the lower
bound remains inside the declared segment. This supplies immutable-range
proof for adjacent length words in relocation-backed piece arrays. It does
not change global readonly properties or general constant propagation.
Explicit volatile markings override both this fact and existing readonly
properties. A relocated pointer alone is insufficient evidence for the
surrounding table.

Nonempty argument arrays require exact full primitive Display callback
identities and the shared aligned stack-pointer proof for each 8/16/32/64-bit signed or
unsigned input. Formatting specifications, generic callbacks and non-Display
traits remain explicit. The pieces are interleaved with default placeholders
and escaped through the shared renderer; precisely one final newline selects
`println!` or `eprintln!`. Empty arrays, empty separating pieces, braces,
Unicode and control characters preserve their output bytes.

The pass replaces only the print call's presentation. All setup assignments,
IR, function prototypes, returns and surrounding statements remain. Existing
descriptor type gaps can still prevent complete primitive functions from
compiling; primitive macro execution does not imply whole-function
recompilability. C and Go output, newer layouts and other formatting sinks are
unchanged. `rustfmt off` restores the runtime-call presentation.

String callback discovery likewise indexes only the forwarding and pad candidates, then rejects every conflicting or unknown alias before reading callback bytes.

`rustfmt on` also extends template-layout formatting to a proven string Display
argument. In x86-64 ELF images, complete object-symbol identities must identify
both a generic reference Display callback and `core::fmt::Formatter::pad`.
The callback must have the exact 18-byte body that loads the first two words of
its argument as string data and length, preserves the formatter argument, and
tail-jumps directly to that pad function. Conflicting aliases, another target,
extra operations and other instruction sequences do not establish this fact.
The generic name itself never supplies a concrete type.

Recovery is restricted to stable Rust 1.93.0/1.93.1 and requires both live,
eight-byte, aligned stack words at the existing formatting call. It constructs
`std::str::from_utf8_unchecked(std::slice::from_raw_parts(data, length))` from
those values. Valid UTF-8 storage follows the original `pad(&str)` call contract;
no string contents are guessed from neighboring memory. Existing literal,
argument, static-format, result-destination and panic-location checks still
apply. Every setup statement, IR operation, prototype and return remains.
Unknown wrappers and derived Debug callbacks remain explicit. C and Go emission
is unchanged.

The String writer runs only under `rustfmt all`: its declared speed study did
not clear the small-C wall-time confidence bound, despite median deltas below
0.2 percent. Under `all` it recovers formatting into an existing `String` only for the verified
Rust 1.93.0/1.93.1 x86-64 little-endian ELF layout. The direct call must resolve
exactly to `core::fmt::write`, with four runtime arguments and a one-byte result.
The writer must derive from a function input through copies or casts. Its vtable
must be aligned and contain six complete immutable, nonvolatile words: String
drop identity, size 24, alignment 8, String's `fmt::Write::write_str` and
`write_char`, and `core::fmt::Write::write_fmt`. Every method requires its full
object-symbol identity; conflicting aliases invalidate that address. The loader
provides a private RELRO extent with its upper boundary rounded down to a full
4096-byte page, without changing global memory properties. Volatile annotations
always override the private immutable-range evidence.

The existing literal or compact-template checks establish all formatting bytes
and arguments. One terminal newline selects `writeln!`; otherwise the renderer
uses `write!`. The writer is cast to the proven String type and borrowed mutably.
A local expression block imports `std::fmt::Write` for this call. The macro's
`is_err()` preserves the original `fmt::Result` zero/success and one/error byte,
with a cast matching the recovered signed or unsigned byte type; boolean results
need no cast. Other result sizes or types remain explicit. Descriptor stores,
result uses, branches, prototypes and IR remain unchanged. Custom writers,
unsupported callbacks and IO-error result layouts do not qualify. Under `on`
and `off` the runtime call is retained, and C/Go output is unchanged.


The Stdout writer likewise runs only under `rustfmt all`, which no preset
selects: its declared speed study did not clear the Go-control CPU and
wall-time confidence bounds, despite median deltas below 1.3 percent. Under
`all` it recovers Stdout `write!` and `writeln!` expressions only for exact
stable Rust 1.93.1 x86-64 little-endian linked ELF implementations. The loader
proves the full `&Stdout` write_fmt body and all four formatting-adapter callback
bodies. All nonrelative bytes, internal branches, external target roles and
symbol aliases must agree. In particular, generic adapter callback names alone
do not establish the writer: write_str and write_char must call the exact
StdoutLock write_all identity. The forwarded write_fmt must use the same adapter
table and core formatting function. The complete table, panic text and location,
code and unwind stubs must be immutable and nonvolatile. Resolved whole-word
relocations are applied before comparison; unresolved, overlapping or partial
relocations in protected spans invalidate recovery. Import slots must have one
exact unresolved binding with the expected identity and zero addend. Private
RELRO evidence uses the same page boundary rule as String writes. The emitter
rechecks every protected byte against its current loader image.

The two verified method bodies distinguish a reference-cell receiver from an
optimizer-promoted inner pointer, even when both have the same method name.
Recovery borrows the original `&Stdout` cell or reconstructs a temporary Stdout
handle from that same inner pointer. It evaluates the original receiver once
and never substitutes a newly acquired stdout handle. The original direct call
must have three runtime arguments and an eight-byte integer result. Existing
literal, primitive, string and flag proofs establish the formatting inputs.

A scoped `std::io::Write` import enables the macro. Matching its Result preserves
zero for success; an error is consumed into its pointer representation, then
converted through usize to the original signed or unsigned integer type. This
preserves the owned error payload for surrounding result handling, without
dropping it or reducing it to a Boolean. Descriptor setup, branches, prototypes
and IR remain. Other writers, producer versions, dynamic formats, callback
profiles and result layouts stay explicit. Under `on` and `off` the runtime
call stays, and C/Go emission is unchanged.

An empty literal stays a runtime call. In the buffered broken-pipe regression,
the Rust 1.93.1 producer reports an error for that call, while a recovered empty
macro built with Rust 1.90.0 reports success. Rebuilding the original empty-call
source shows the same compiler-version difference: original and macro agree
within 1.90.0, 1.93.1 and 1.99.1. This is a standard-library-version boundary,
not evidence that a same-version macro changes the result. Recovery refuses it
because the supported older execution compiler does not preserve the producer's
behavior. Six other recovered forms match across all three execution compilers;
no broader compiler-version equivalence is inferred.

### Rust integer store values

`ruststorevalue.rs` converts a STORE value to the integer type reached
through the rendered pointer when their 1-, 2-, 4- or 8-byte primitive widths
match but their signedness differs. The value keeps its bits; for example,
a `u64` expression assigned through an `i64` pointer receives `as i64`.
The shared Rust integer conversion helper retains the source width of
context-dependent literal expressions before applying the destination cast.

The pointer is emitted once as the assignment destination and the complete
value expression once as its right-hand side. Named pointers use their
rendered declaration type; implied field pointers use their read-facing type.
The emitter restores its expression modifiers after rendering the value.
Cast suppression retains its existing output. Enums, floats, booleans,
pointers used as values, mismatched widths and unsupported integer widths
retain their prior paths in this conversion.

`ruststorewidth.rs` uses the STORE value varnode's byte count to determine
the physical write width. When a primitive value or the destination pointee
disagrees with that width, Rust output converts the value to an unsigned
integer of the physical width and calls `core::ptr::write_unaligned` at the same
address. The supported widths are 1, 2, 4, 8 and 16 bytes, including unknown
16-byte integers as `u128`. It checks through implied, same-size pointer
conversions because a typed pointer cast can hide a narrower destination and
require alignment the physical store did not require. A proven exact record
field, array place or indexed array element supplies its raw address without
borrowing it. The write
evaluates the converted value before the address, once each, just like a Rust
assignment.

Matching scalar widths keep the existing output. An unproven place, aggregate,
float or enum mismatch stays visible with a diagnostic and no scalar cast.
The width repair applies only to ordinary, byte-addressed stores through
32- or 64-bit addresses, excluding known volatile storage, and follows the
existing Rust cast suppression setting. C and Go keep their existing paths.


### Rust raw-pointer indices

`rustptradd.rs` renders a raw-pointer PTRADD as
`base.wrapping_byte_offset((index as isize).wrapping_mul(scale))`.
The byte scale comes from the instruction, so it does not depend on the
recovered pointee's Rust layout. Index conversion and multiplication retain
modular address arithmetic. Literal-dependent index expressions keep their
recovered integer width before the `isize` conversion. A value use adds one
dereference; an address use leaves a raw pointer without creating a reference.
The base and index each appear once, in their existing order. A different
output pointee receives an explicit pointer cast.

This path requires matching 32- or 64-bit raw-pointer and integer-index
widths, byte-addressed pointers and a constant scale. Array-valued sources,
constant bases, relative pointers and implied PTRSUB/COPY bases retain their
existing paths. These exclusions avoid treating an array value as a pointer
receiver. `nocastprinting` retains its previous diagnostic output. This
corrects raw-pointer index syntax; it does not infer array layouts or repair
unrelated pointer arithmetic and memory widths.

### Rust array index conversions

The Rust generic PTRADD subscript path renders a nonconstant primitive integer
index as `usize`, as required by Rust arrays and slices. The complete index
expression is evaluated once. Its rendered integer type and any literal-dependent
arithmetic retain their original width before the target-sized conversion; the
bounded integer-context query refuses expressions whose context cannot be
established. The conversion applies to load, store and array-notation address
expressions. Existing constant subscripts retain Rust's contextual type inference.

The helper accepts matching varnode/type widths of 1, 2, 4 or 8 bytes and excludes
enums and noninteger types. Cast suppression retains diagnostic output. The
raw-pointer wrapping path and plain pointer-addition notation are separate paths.
This repairs valid array indexing without establishing correctness of raw-pointer
fallbacks, global byte-scale recovery or uninitialized local arrays. Proven
array-place addresses use the raw-address path described below. The native regression checks complete emitted field and nested-array
bodies, valid addresses, all store and guard bytes, callback order, and literal
shift expressions against C at both optimization levels.


### Rust raw array addresses

`rustarrayaddr.rs` forms a raw pointer to a proven whole-array place with
`&raw mut`, then applies the PTRADD byte scale using `wrapping_byte_offset` and
`wrapping_mul`. It casts the result to the recovered output pointer type. This
avoids subscripting, bounds checks, references and array loads when computing an
address, including a valid one-past pointer. A same-width primitive integer cast
of the same proven array place also takes its raw address before the cast; Rust
has no implicit array-to-pointer decay.

The proof accepts an implied PTRSUB at the exact start of a nonempty struct
array field, or offset zero through a pointer to a nonempty array. It excludes
unresolved fields, unions, relative pointers, non-byte-addressed pointers and
other array-place forms. PTRADD requires matching 32- or 64-bit pointer and
primitive integer-index widths and a constant byte scale. The existing bounded
integer-context query preserves literal-dependent index arithmetic before
converting to `isize`. Each operand is evaluated once. Load/store uses retain
the array-index path. Cast suppression retains diagnostic output, and disabled
array notation retains its previous PTRADD path. Array projection still requires a valid containing
object; this does not establish correctness for arbitrary null or dangling bases.

The native regression compiles complete emitted functions at both optimization
levels and compares pointer bits with C. It covers signed and unsigned indices,
integer, floating, pointer and boolean array fields, nested arrays, one-past
addresses, callback order and modular integer address arithmetic. The same
functions run over readable and protected memory without reading the array.


### Rust array-to-pointer conversions

`rustarraydecay.rs` handles a proven array place consumed as a raw pointer
by a return, assignment, STORE, known call parameter, or explicit cast. It takes
`&raw mut` of the whole array and casts to the consumer's pointer type. The place
is evaluated once, without loading the array or constructing a reference. This
also covers constant one-past expressions represented as a pointer-to-array
advance followed by implicit decay.

The array-place proof is shared with raw array addresses. Source and target
pointers must have matching 32- or 64-bit widths, use byte addressing, and not
be formal relative pointers. The bounded search can cross at most seven implied
COPY or CAST operations whose inputs and outputs remain pointers of that same
width; it cannot cross a load, call, integer conversion, or explicit variable.
These bit-preserving pointer conversions are subsumed by the actual consumer's
pointer cast, including erased `void *` returns and pointer-to-array results.
Unknown call parameters, unproved array forms, and value loads retain their
existing paths. Cast suppression retains diagnostic output. Array projection
still requires valid containing storage; this does not repair wide scalar
stores recovered as byte arrays or establish arbitrary base-pointer validity.

The native regression compiles 97 complete emitted bodies and compares their
pointer bits with C at both optimization levels. It covers twelve element types,
whole arrays and fields, explicit casts, pointer stores with guard words, calls
and callback order, and constant one-past addresses. Readable and protected
mappings verify these address computations do not load the array contents.


### Rust complete array initialization

`p9_emit/printc/rustarrayinit.rs` renders consecutive scalar COPY writes covering
every element of a recovered integer array, in increasing index order, as one
whole-array assignment. This initializes a previously uninitialized Rust local
without zero-filling or manufacturing values. The existing COPY value renderer
retains the original constants and integer conversions.

The complete cover must remain inside one basic block with no intervening
operations. Every output must be a nonvolatile local element of the same array
symbol and type, with exact element width and no alignment padding. Inputs are
constants or explicit named local values independent of that array; implied
expressions, global/volatile reads, and reads of the destination or any physically
overlapping source-high storage view are not moved.
Incomplete, duplicate, reordered, mixed-symbol, and interrupted writes retain
their ordinary statement rendering. No target-language-specific change to
variable grouping is made. Complete native Rust formatting-consumer regressions
compile and execute the resulting bodies against their original binaries.

### Rust zero values for byte-array stores

With `rustarrayzero on`, `rustarrayzero.rs` renders a constant-zero STORE
value as `[0; N]` when
its recovered destination is exactly an N-byte integer array. The constant's
varnode width must equal the array's storage size, and the positive element
count must equal that size. Elements must have size and alignment one, be
primitive signed, unsigned, or unknown integers, and not be enums. The array
literal is contextually typed by the unchanged destination. Zero has the same
all-zero byte representation for every accepted element type and endianness.

The conversion changes only the value of the STORE. It preserves the original
address expression, its evaluation count, the store width, and the destination's
alignment; a byte array is not recast to a more strictly aligned integer pointer.
Nonzero or nonconstant values, mismatched widths, noninteger elements, and other
aggregates retain their previous paths. Cast suppression remains diagnostic.
This corrects an invalid scalar-to-array assignment without changing wide type
recovery or repairing unrelated scalar STORE-width mismatches.

The native regression compares complete emitted bodies against C at both
optimization levels. It checks all memory and guard bytes for wide zero stores,
array fields, constant and variable offsets, and a counted pointer callback,
including deliberately unaligned byte-array storage. Scalar, nonzero, and copy
controls retain their output. The additional retained six-function wide-store
bundle also checks carry boundaries and exact source/destination aliasing.

`rustarrayzero` is off in every preset. Its initial default-on build measured a
5.075% CPU median increase on a small C control over 64 balanced pairs, exceeding
the 5% budget; wall median changed by -0.119%. The C path does not call this Rust
helper, so this records the measured failure without attributing a cause. The
original measurement is retained and the correction ships as an explicit opt-in.

**Post-increment** (`postinc`, default on, C output only; unlace;
`crates/unlace-emit/src/p9_emit/postinc.rs (ActionPostIncrement)`,
run after the final structure): an in-place pointer step `p = p + c` (an
`INT_ADD` of a constant `c`, or a `PTRADD` of one element of `c` bytes, whose
output and first input are the same variable) prints nothing, and the LOAD or
STORE before it prints its pointer as `p++` (`printc/ (PrintC::push_post_increment)`,
token `POST_INCREMENT`, a postfix like the call parentheses), when the stepped
value is read by exactly that LOAD or STORE besides the step, the access is
`c` bytes and `p` points to `c`-byte elements (so `p++` steps the same bytes),
the access is not a stack byte copy, and the statement holding the access is
the one printed right before the step in the same block. `v = *p; p = &p[1];`
prints `v = *p++;`, `*d = c; d = &d[1];` prints `*d++ = c;`. A step that goes
through a copy the loop also compares (`v2 = &a0[1]; v1 += *a0; a0 = v2;`) is
left as it is (`tests/stages/postinc.toml`).

### MSVC throws (`msvceh`)

`msvceh` (default off) uses `crates/unlace-emit/src/p9_emit/msvcthrow.rs`
to print a direct C-output call of `_CxxThrowException` (any leading
underscores, any x86 `@n` suffix) that passes both arguments as a `throw`.
With both arguments the constant 0 it prints `throw` (a rethrow). With both
non-zero it prints `throw` followed by the object the first argument points
to, read the way a load through that pointer is printed
(`printc/ (push_msvc_throw)`): an address-of-variable argument prints as the
variable (`throw v1`), anything else as `*p`. The `throw` token is a unary
prefix with the precedence of an assignment. Any other call shape prints as a
call. The thrown type is not printed here; it stays on the `ThrowInfo<T>` label
of the second argument and, on x64, on the call-site comment.

### Itanium throws (`itaniumeh`)

Under `itaniumeh` (default on, see the option row in `phases.toml`) a direct
C-output call of `__cxa_throw` (leading underscores and any `@plt` suffix) with
its three arguments (object, `typeinfo`, destructor) prints as `throw *p`,
where `p` is the object the first argument points to, read the way a load
through that pointer is printed (`printc/ (push_throw_call)`). A call of
`__cxa_rethrow` with no argument prints as a bare `throw`. The module is
`crates/unlace-emit/src/p9_emit/itaniumthrow.rs` and reuses the `msvceh`
throw token and argument printing. The allocate and construct calls that precede the throw print as calls by default. With `itaniumthrowfold` on (default off), `printc/ (push_itanium_throw_fold)` prints the throw as `throw T(args)` and drops the `__cxa_allocate_exception` and constructor statements, when the object is a fresh allocation whose constructor call sits in the same basic block with nothing else reading the object in between, and the constructor's name spells its class (`T::T` or `ns::T::T`). The pairing is `crates/unlace-emit/src/p9_emit/itaniumthrowfold.rs`; a stripped or mangled constructor name folds nothing.
With `itaniumeh` off the calls print as calls.

### Apple unified-logging calls (`oslog`)

`oslog` (default on) uses
`crates/unlace-emit/src/p9_emit/oslog.rs` to print an Apple
`os_log` call with its arguments. The macros do not pass the arguments
themselves: the caller packs them into a stack buffer and passes its address and
size, `_os_log_impl(dso, log, type, format, buffer, size)`. Byte 0 of the buffer
holds summary flags and byte 1 the argument count; each argument follows as a
descriptor byte (the argument kind in the high nibble, its privacy in the low
one), a size byte and the value bytes. Read raw, a log statement is a constant
header store, one store per argument and the call,
`v1 = 0x4000100; v8 = v2; _os_log_impl(0x100000000,v3,0,"fmt %d",&v1,8);`.

The callee is identified by its name with leading underscores removed:
`os_log_impl` and its `error`, `fault` and `debug` variants (buffer and size in
the fifth and sixth argument), `os_signpost_emit_with_name_impl` (seventh and
eighth), and the kernel's variadic `os_log_internal`, which takes no buffer.
The buffer must resolve to a constant stack offset and the size to a constant of
at most 1024 bytes. The bytes are read only from the pre-call inputs of the
stack INDIRECT effects of that exact call, the same evidence the Rust print-argument recovery (`rustfmtargs.rs`) uses
for its descriptor cells. An input's constant bytes are read through copies,
zero extensions, PIECE and AND/OR with a constant mask, so a header written as
a partial store into a wider frame slot still reads. Every buffer byte must be
covered exactly once. The header, every descriptor and every size byte must be
constant; there are at most 48 items, each of width 1, 2, 4 or 8, and the items
must end exactly at the size. Anything else keeps the raw call.

An item whose bytes are all constant prints as that constant. Otherwise the
cells inside its slot must hold one value: a single cell of exactly the slot,
or cells that are byte pieces (SUBPIECE, also through a whole-byte logical
right shift) of one variable of the slot's width at the matching offsets, the
form an unaligned or split frame store takes. That variable prints in the
buffer's place when it still holds the value at the call: it is a constant, it
is a variable no other instance of its high-level variable assigns, or no
statement between the store and the call in their block assigns it (the call's
own INDIRECT effects excepted). Otherwise a single exact cell prints as the
frame variable it is, and a multi-cell value refuses the decode.

A store into the buffer is not printed when it only fills it: it is the COPY or
SUBPIECE that defines the cell, its output has no reader but the call's effect,
and that effect is read by nothing but later calls' effects and merges of them.
Header and descriptor stores are hidden under the same rule. The variable the
store wrote keeps its declaration. The call prints as
`_os_log_impl(&__mh_execute_header,v3,0,"fmt %d",v2)`: the first four inputs,
then the items, then nothing for the buffer and size.

The first argument is the image's `__dso_handle`, the address of its Mach-O
header. On these calls, and on `os_log_internal`, a constant first argument
that is exactly the address of a global symbol named `__mh_*` or `__dso_handle`
prints as `&` and that name. A stripped image (the kernel) keeps no such symbol,
so a constant whose loaded bytes are a 64-bit Mach-O header (`0xfeedfacf`) is
named after the symbol the linker defines for its file type:
`__mh_execute_header`, `__mh_dylib_header`, `__mh_dylinker_header`,
`__mh_bundle_header`, else `__dso_handle`. No other constant is renamed, because
the same value (`0x100000000` is also `1 << 32`) is an ordinary number
elsewhere.

Only C output is affected. Turning the option off restores the raw call, the
buffer stores and the header address. On iOS 16.4.1 `trustd` the decode
succeeds at 398 of 404 log calls; the rest store an argument the decode cannot
attribute to one variable at the call (an implied expression split across
cells) and keep the raw form.

### Go defer chain header (`godefer`)

`option godeferexit` (default off, Go images only) prints, before each `return` that a registration reaches, one statement line per deferred call that runs there, last registered first (`p9_emit/godefer_exits.rs`). A registration reaches a return when its block dominates the return block, or sits earlier in the return's own block. The raw `runtime.deferproc` call still prints; the lines are added before the return from `emit_statement` and `emit_block_if_return`. A return that reaches the expression printer without a statement line (a ctree return) gets its deferred calls inline, as `/* defer name(...) */` before the keyword.

`option godefer` (default off, Go images only) prints the defer chain of a function in its header comment, after the prototype's preceding comments and before the header warnings. The function calls `runtime.deferproc` at each registration on the non-open-coded path, `runtime.deferreturn` at exit and `runtime.gorecover` for `recover()`. A function with at least one `deferproc` call gets `/* Go defer chain detected */`, or `/* Go panic recovery: defer/recover chain detected */` when it also calls `gorecover`, then one `/* defer <name>(...) */` line per distinct constant funcval, named by the function symbol at that address and `sub_<addr>` otherwise, a `/* defer <opaque funcval>(...) */` line when a funcval is not a constant, and `/* recover() */` when the frame recovers. Lines print as plain block comments, not warning slugs, and do not change the body. The registration and unwind calls keep their raw form. Open-coded defers (Go 1.14 and later) call no `deferproc`; a function that calls a defer wrapper `<f>.deferwrap<N>` (Go 1.22 and later, the closure of each defer statement) gets `Go open-coded defer chain detected` and one `defer <wrapper>(...)` line per wrapper. Option off, or any non-Go image, prints the function exactly as before, so no datatest moves.

## (unlace) Printing through the C syntax tree

The design is `docs/architecture/ctree.md`. `PrintC::emit_function_body` builds
a C syntax tree for every function before it prints the body, unless the printer
is in flat mode (flat printing walks the basic blocks through `emit_block_graph`
with no tree). The tree walk (`printc/ctreeprint.rs`, `emit_ctree_stmt`) prints
graph sequences, leaves and multi-goto blocks itself and chooses the emitter for
every other statement kind. A condition block is built like any other block, its
statements marked as a condition (`CTree::is_condition`), and prints through the
tree under the `NO_BRANCH` and `ONLY_BRANCH` walks; of the statement rewrites only
the `try` form and the `iteboolean`/`iteregion` assignment forms (which the block
printer also applied inside conditions) reach condition statements. A
`BlockCondition` is a sequence of its two clauses printed by
`emit_block_condition`. Only a block past the builder's depth bound, and flat
printing, reach the block printer's own dispatch, `emit_block_raw`. The elements of a
`BlockList` print from the tree's sequence statements (`emit_list_items`), so a
rewrite that changes a statement changes what its list prints. Before any other
rewrite, `ctree_rewrite` turns each `if` on an `eh_unwinding()` exceptional edge
that prints as `try { ... } catch (..) { ... }` (`itaniumeh`: one arm starts at a
landing pad, or the call the edge follows names the pad) into a `Try` statement
holding the condition block, the arm inside the `try`, the pad and the handler arm;
`emit_block_if` prints that statement, and no later rewrite folds it. Under `msvceh`, an MSVC `try` with several catch funclets gives its call one bare exceptional edge per handler (a block holding only that edge's own `eh_unwinding()` test, each the else of the one before); `eh_try_chain` takes those following edges into the same `Try` as further `catch` clauses, in handler order, so one `try` prints a `catch` per handler. The DEX `try` forms are decided the same way: an `if` that opens a `try` on its
own (`java_try_shape` with `java_try_standalone`) becomes a `JavaTry` statement
before any other rewrite, and a list holding a `try` dispatch is recorded on its
sequence (`CTree::set_java_list`); `emit_block_if` and `emit_list_items` read
those (`is_java_try`, `list_java_try`). A list's `try` form (an exceptional-edge `if` whose normal path never
falls through, followed by the landing pad that starts the rest of the list) is
recorded on the list's sequence as a `ListTry` (`eh_list_try_match`); only part
of a list (the rest of a switch arm or goto block) is matched while printing. The
`if` whose edge is the enclosing `try`'s own (printed as its call and normal
path only) is found from the tree: `open_try_pad` walks the block's parents to
the nearest `Try` statement or list `try` form whose normal path holds it
(printing descends only into a block's components, so that is the `try` printed
around it). The tree lives in
`crates/unlace-ctree/src`: `unlace_ctree` holds the statement and expression
arenas and the tree's maturity (`built`, `statements`, `rewritten`, `final`,
which only rises), and `unlace_ctreebuild::build` makes one statement per
structured block from `sblocks.root`: a `BlockList` or `BlockGraph` becomes a
sequence, a `BlockCopy` or `BlockBasic` leaf an ops statement, a `BlockIf` an
`if` whose pre-statements and condition both name the condition block (an
if-goto's body is a goto statement), a `BlockWhileDo` a `for` statement when it
carries its initializer and iterator ops and a `while` otherwise, a `BlockDoWhile`
a `do`-`while` whose condition is its body's branch, a `BlockInfLoop` an infinite
loop, a `BlockSwitch` a switch over its components, a `BlockGoto` a sequence of
its body and a goto statement, and a condition or multi-goto block an opaque
statement.
Nesting deeper than 2048 blocks stays opaque. `split_statements` then takes the
tree to `statements`: each leaf holds its basic block's ops in order (a
`BlockCopy` through the block it mirrors; a leaf of more than 2^20 ops is not
split), and the leaf printer (`emit_basic_block_ops_in`, with the same filters
as the block walk) prints from that list. `PrintC::ctree_rewrite` first moves three print plans
into the tree (`ctree_take_plans`): each `if` `switchmerge` prints as a switch
becomes `SwitchOf`, and `emit_block` asks `switch_of`; `gotonext`'s goto types go
onto the tree's goto statements (an if-goto's body, a goto block's jump), a goto
block whose jump it drops loses that statement, and `emit_block_if` and
`emit_block_goto_from` read both from the tree (`tree_goto_type`); the
`voidtailreturn` `RETURN` is removed from the op list of the one leaf holding
it, and the printer's own check is cleared. It then takes the tree to `rewritten`:
every `if` that the `iteboolean` test and then the `iteregion` test (the same
tests, in the same order, that `emit_block_if` made while printing) accept becomes
an assignment statement (`dest = cond`, `dest = !cond`, or `dest = cond ? A : B`
over the two arms' ops). `emit_block_if` asks the tree for that form
(`ite_form`): a rewritten `if` prints as its assignment, any other as an `if`;
without a tree it runs the two tests itself.

With `option boolreturn on` (C output; default on since issue #9's DecBench A/B), the same pass turns an
`if`/`else` without a goto whose body and else are each a `BlockCopy` leaf with
no label line and no comment printing exactly one statement, a `RETURN` of the
constant `1` in one arm and `0` in the other, into a return statement whose value
is the condition, negated when the body returns `0`. `emit_block_if` prints it
(`return_form`, `emit_block_if_return`) after the assignment forms: the
condition block's statements above it as for an `if`, then `return ( cond );` or
`return !( cond );` through the `ONLY_BRANCH` render of the header, with the
body's `RETURN` as the statement's markup.
The positive form `return ( cond );` is taken only when the condition's value is
already `0` or `1` (`cond_is_boolean`): a `BlockCondition` chain, or a leaf whose
`CBRANCH` tests an op with a boolean output that is not `BOOL_NEGATE` and that the
`truthycond` render does not print as a bare operand (`x != 0` printed as `x`); a truthy
test that prints as `!x` (an unflipped `x == 0`, or a flipped `x != 0` whose `!` the
comparison absorbs) is `0` or `1` and qualifies.

After that statement loop, the same option folds the trailing run of each sequence
built from a `BlockList` or a `BlockGraph` (`fold_return_run`; in a graph each folded `if`
must fall through to the next statement, its one out edge going to that statement's
block, `falls_to`), and, before the sequences, each `if`/`else` without goto whose two
arms are each a run value (a leaf `return_term` accepts or a `folded_return`) into one
`return` joined the way `combine_return` joins a guard and the rest of a run
(`fold_return_ite`: `if (c) { ...run... } else return 0;` becomes `return c && ...;`).
The function body's root is usually a `BlockGraph`, so top-level runs need the graph
case. The tail is a leaf that
`return_term` accepts: one `RETURN` of an integer or boolean type whose value is
the constant `0` or `1` (directly or through an implied `COPY`), or a value
defined by an op with a boolean output (through `COPY` and `INT_ZEXT`) that binds
tighter than `&&` (an implied `BOOL_AND`, `BOOL_OR` or `BOOL_XOR` is refused, a
variable holding one is kept). Walking back from the tail, each `if` without else
and without goto whose body leaf `return_term` accepts joins the run
(`return_guard`: built from its own block, condition still a `Branch` of the
block's condition, not a switch-merge or exception `if`), and the run's value
folds right to left (`combine_return`): `c ? 0 : T` is `!c && T`, `c ? 1 : T`
is `c || T`, `c ? X : 0` is `c && X`, `c ? X : 1` is `!c || X`, two different
constants are `c` or `!c`, two values stop the walk. Every `if` but the first
of the run must have a condition leaf that prints nothing before its test, with
no label line and no comment, or a `BlockCondition` (`a && b`, `a || b`) each of
whose components is one (`clean_guard_cond`); an `if` that fails it can only
be the first, and the walk stops there, unless its condition is a `BlockList` that
carries guards in front of its test (`fold_cond_list_guards`). The structurer
concatenates a collapsed guard `if` with the next guard's condition block, so that
guard's condition is `[if (g) return K;, test]` and the leading guard prints as a
statement before the test. When every leading component is an `if` without else and
without goto, not a switch-merge or exception `if` and not rewritten by the tree
(`cond_list_guard`), whose body leaf `return_term` accepts, and the test and every
leading guard's condition after the first print nothing (`clean_guard_cond`), the
guards join the run right to left, the test standing for the list's condition; the
first guard's own condition list folds the same way, and the walk goes on from the
first guard's condition. `emit_block_if` then prints the run from that first
condition, so the guards do not print again: `if (a) return 1; if (b) return 1;
return c;` at a function body's root is `return a || b || c;`. A value that ends as the bare positive
condition must pass `cond_is_boolean`. The first `if` of the run becomes
`Return` with the folded value and the tail's `RETURN` as markup; the later ones
and the tail become empty sequences. `emit_block_if` prints the first through the
same `return_form` path, so its condition block's statements print above the
`return`; `emit_return_value` parenthesizes a `||` operand of `&&` and a `?:`
operand and a `&&` operand of `||` (`emit_return_operand`). Runs fold inner sequences first
(statement order: the tree is built children first), and a guard body or a tail may
also be a statement an earlier fold made a `return` of a `0`/`1` value (`Branch`,
`Not`, `&&` or `||`), alone or as the one non-empty statement of its sequence, whose
first condition passes `clean_guard_cond` (`folded_return`): `if (c) { if (!a) return
0; return b < d; } return 0;` folds to `return (c) && (a) && b < d;`. A `Not` of a condition leaf ending in a `CBRANCH` prints by
flipping that `CBRANCH` for the one render instead of printing `!` (`return_not_flip`), so
the comparison prints its complement (`!(v1 <= v2)` prints `v2 < v1`, `!(!x)` prints
`x`); when the `Not` is the whole returned value, only a flippable comparison that
still prints as a comparison (not a `truthycond` bare operand, not a `BOOL_NEGATE`)
flips, so the value stays `0` or `1`. The run is contiguous and every folded body is a
bare `return`, so C's own short-circuit evaluation runs the same tests in the
same order and evaluates nothing the binary skips.

With `option charnum on` (default off), `push_char_constant_ir` prints a one-byte constant
of a character type as a number instead of a character literal when it is zero or not
printable (outside 0x20-0x7e) and the reading op is an ordered comparison or an integer
arithmetic or bitwise op, or, for a non-zero value, an equality (`unlace_charnum::as_number`):
`'\\0' <= c` prints `0 <= c`, `c == '\\x03'` prints `c == 3`. A printable character, and a
zero read by an equality, a store, a copy or a call, keep the literal.

With `option constright on` (C output; default off), `op_binary_ir` mirrors an integer `<` or
`<=` whose first operand is a constant and whose second is not (`unlace_constright::mirrors`):
it prints the other comparison token (`token_mirror`: `<` and `>`, `<=` and `>=`, taken after
any negated token is resolved) and the operands in the opposite order, so `0x3b < x` prints
`x > 0x3b`.

With `option signeddec on` (default off), the integer path (`signed_decimal`, at the
constant push of `push_vn_explicit_ir` and the two token builders that predict it) prints a
constant read as a signed integer in decimal when no symbol or type fixes its format, its
signed magnitude is below 0x10000 and the reading op is not a bitwise `&`, `|`, `^` or shift
(`unlace_signeddec::decimal`). Unsigned constants keep `mostNaturalBase`.

With `option retternary on` (C output; default off), an `if`/`else` the forms
above leave, whose arms are such leaves each printing one `RETURN` of a constant
or an explicit variable, becomes one return (`return_ternary_shape`): a `1` or
`0` arm against a `bool`-typed variable `x` gives `Or`/`And` of the condition (or
its negation) and `x` (`c ? 1 : x` is `c || x`, `c ? x : 1` is `!c || x`,
`c ? x : 0` is `c && x`, `c ? 0 : x` is `!c && x`); any other pair gives
`Ternary(cond, A, B)`. `emit_return_value` prints the value: a condition through
its `ONLY_BRANCH` render, an arm as its `RETURN`'s value, and `?`/`:`/`&&`/`||`
between operands.

With `option noretfirst on` (C output; default on; the option also breaks
P8's terminal-arm tie toward the no-return arm, `docs/spec/08-structuring.md`),
the pass then takes an
`if`/`else` without a goto, neither rewritten above, whose structured arms
differ in whether they have an out edge (one returns or ends in a no-return call,
the other falls through). The arm without an out edge becomes the `if`'s only
body and the other arm follows the `if` (`Seq[if, arm]`, `hoisted_after`). When
that arm was the else, the condition's `CBRANCH` goes into `flipped_branches` and
the `CBRANCH` render flips it, so it prints as any negated branch does; the
condition must then be a single `BlockCopy` leaf ending in that `CBRANCH`. The
`if` must sit in a list or graph that no enclosing statement prints as a
condition (`in_statement_position`), and must not be a switch-merge `if` or an
Itanium exception `if`. `emit_block_if` prints it with no else, the body through
`emit_part` (`CTree::stmt_for` finds the `if` inside the sequence), then the
moved arm under `NO_BRANCH`.

With `option nestedand on` (C output; default on), a last pass over the
statements, outermost first, folds an `if` with no else and no goto whose body is
another such `if` (not rewritten above) into one `if` over `And(cond, inner)`,
while the inner `if` prints nothing before its test (`header_prints_nothing`, no
comment, no label), its condition is a single `BlockCopy` leaf, and neither is a
switch-merge or Itanium exception `if`; the fold repeats on the new body.
`emit_block_if` prints the header through `emit_cond_expr`, which prints an
`And` exactly as `emit_block_condition` prints a `&&` of two condition blocks: the
left operand in the `ONLY_BRANCH` state, the `&&` token, the right leaf
comma-separated, each parenthesized. DecBench parses each `&&` with its own
result node, so the nested form is not isomorphic to the source's `if (a && b)`:
on DecBench O2-noinline (33,396 functions, DecBench GED) the pass alone moves
the sum by -588 (149 functions better, 26 worse) and by -79 more on top of
`condcallpush`, with no measurable time cost on bash, sshd, ip, certtool and ls.

With `option orexit on` (C output; default off), a pass over every sequence,
before the `nestedand` pass, folds adjacent `if`s without else into the first
while they leave the same way (`fold_equal_exits`): if-gotos to one target whose
`gotonext` goto type matches, or bodies each printing only a `return` of the same
constant (value and size) or the same explicit HighVariable. Every `if` after the
first must print nothing before its test, have a single-leaf condition with no
comment and no label, and every `if` must be in statement position and not a
switch-merge or Itanium exception `if`. The first `if`'s condition becomes
`Or(cond, next)` and the folded `if` an empty sequence, which prints nothing.
It stays off: on DecBench O2-noinline it fires on 6 functions and moves the
GED sum by +13 (2 better, 4 worse).
`emit_cond_expr` prints `Or` as it prints `And`, with the `||` token.

The walk is `printc/ctreeprint.rs`. The body prints from the root's
statements; `emit_block` first asks the tree for the statement built from its
block, and the walk prints a `BlockGraph` sequence (each statement in its own
`begin_block`/`end_block`), a leaf (`emit_block_copy` or `emit_block_basic`),
and the components the block printers take through `emit_part`: a plain `if`'s
body and else, a `for` or `while` body, a C `do`-`while` or infinite loop's body,
and a goto block's body come from the statement the tree holds in that place
(`CTree::part`). Anything else, including every special form of `emit_block_if`
(`try`, `iteregion`, `iteboolean`, a switch plan) and every `BlockList`, prints
through the block printer's own dispatch, and the children it prints come back
through `emit_block`. At `built` each of these prints exactly the calls the
block printer makes for the same block, so the output with the option on is the
output with it off; a difference is a bug. The tree is dropped when the body is
printed.

**The tree schedule.** `PrintC::ctree_rewrite` is only a runner. Every rewrite of the
tree described above is a row of one schedule (`tree_schedule`, `printc/ctreeprint.rs`):
a name, the level the tree has when the row runs, and what it runs. The runner takes the
levels in order (`built`, `statements`, `rewritten`, `final`). For each row it raises the
tree to the row's level and runs it; within a level the callbacks an embedder registered
at that level run first, in registration order, then the built-in rows that take the tree
to the next level:

| Level | Built-in rows, in order |
|---|---|
| `built` | `statements` (`split_statements`), `plans` (`ctree_take_plans`) |
| `statements` | `tryforms`, `iteforms`, `boolreturn`, `retternary`, `noretfirst`, `returnruns` (the `boolreturn` folds), `orexit`, `nestedand` |
| `rewritten` | `listtries`, `resttries`, `javarests`, `switcharms`, `labels` |
| `final` | none: the tree prints |

Each `if` row visits, in statement order, the statements that are their block's own node
and whose block is a `BlockIf`, and skips one an earlier row gave a form (`tryforms`: a
`Try` or `JavaTry`; `iteforms`: an assignment; `boolreturn` and `retternary`: a `return`),
so the rows give the result the former single statement loop gave: the `try` forms, then
the assignment forms, then, outside conditions, `boolreturn`, `retternary` and
`noretfirst` in that order of precedence. A row whose option is off, or whose output
language is not C where the option is C-only, does nothing.

A registered callback (`TreeHookRegistry` on the architecture,
`crates/unlace-ctree/src/ctreehooks.rs`; `ArchTreeHookExt::on_ctree`;
`Decompiler::with_tree_hook` in `unlace::unstable::ctree`) gets the tree for writing and
the function for reading. At `built` it sees one statement per structured block; at
`statements` the split leaves with the print plans moved in; at `rewritten` the result of
the built-in rewrites, before the label lines, the recorded `try` forms and the switch
arms; at `final` the tree that prints. The printer prints from the tree and from the
structured blocks its statements name, so it honours the edits the built-in rows make: an
op taken out of a `Stmts` leaf is not printed, a graph or list sequence prints its
statements in the tree's order, a statement turned into an empty sequence prints nothing,
and the `return`, `&&`/`||` and moved-arm forms print as described above. A callback runs
once per print of a function, and one decompile prints a function more than once when line
mappings or tokens are asked for (the text, then the markup pass), so it must make the
same edit each time. A panic in a callback is a panic while printing: the function fails
with `panic while rendering C / extracting variables`, the printer is returned cleared
(`ArchPrintExt::with_print`), and the callbacks stay registered for the next function. With no callback registered the schedule is the built-in rows alone
and the output is unchanged. With `UNLACE_STAGE_DIFF` set, each row reports the lines of
the tree's dump (`CTree::dump`) it changed, as stage `ctree:<row name>`.

**The exported tree** (`--ctree`; `p9_emit/ctreeexport.rs`, `printc/ctreerecord.rs`). With
`DecompileOptions::want_ctree` the markup render of a function is a *tree-capture render*
(`PrintC::doc_function_capture`, reached through `print_c_with_ctree`): the token render
of `doc_function_tokens`, in which the RPN driver also records one node per `push_op`
(the operator token, the op, whether `parentheses_top` put it in parentheses) and one per
`push_atom` (the atom's text, tag, op and Varnode), each with its parent (the entry on top
of the RPN stack when it was pushed) and the range of captured tokens it printed, plus
the token ranges the driver itself printed (`emit_op`, its parentheses). The emitter also
marks where the function begins and where each `begin_statement`/`end_statement` pair
lies in the token stream. The reported text is still the plain render; no other render
records anything, and `code` is byte-identical with and without the capture.

`ctreeexport::build` turns the capture into an `ExportTree` (a `function` node over
typed nodes; the kinds and members are listed in `docs/cli.md`, "The JSON documents",
`--ctree`):

- A constant (`const` node) has a `type` when the printer printed it for a Varnode. The
  constant branch of `push_vn_explicit_ir` records that Varnode and the op that reads it
  (`rpn_constant`), and the type is `fd.vn_type_read_facing(vn, op)`: the type the printer chose
  the spelling with, spelled as every other `type` in the tree (`declarator_parts`). A constant
  the printer spells from a value alone has none: a subscript index, a call argument with no
  Varnode behind it (the `0x10` of `memcpy(dst, src, 0x10)`), a `case` label, the `true` of a
  `while`. On seven fixture binaries checked for this change (the sample and six x86-64 fixtures), 1,352 of
  8,261 constants carry a type; 6,133 of the 6,909 untyped ones are subscript indexes, 764 call
  arguments, 11 case labels and one `while` condition. The type does not change
  the text: the reference printer prints the tree the same way with or without it.

- An expression is the recorded node and the recorded nodes under it. A `HiddenFunction`
  token is its one operand. A binary operator applied again to one of its own operands
  with no parentheses between them (the operand is a recorded node with the same token
  that the driver did not parenthesize) is one node: its children are the operands of the
  whole chain in print order, and its `addresses` are those of every operator of the
  chain. `a + b + c` is so one `add` node over three operands, whichever way the ops
  nest; it reads as C reads the text, `(a + b) + c`. The same holds for a binary operator
  applied again to its *first* operand in parentheses, which is how the driver writes
  `||` and `&&` (`((a || b) || c) || d`): the node follows that spine of parenthesized
  first operands, holds all the operands, and is `grouped`; the reference printer writes
  the parentheses back. A 32-term byte-mask test in a vectorized string routine is so one
  node, not 64 levels. An assignment token never chains (`a = b = c` groups to the right
  and stays nested). The operators the builder reads outside the driver chain the same
  way (`a || b || c`). A `FUNCTION_CALL` node becomes a `call` whose arguments are
  the operands of its comma operators, in order. A node the driver parenthesized is a
  `paren` over it. A recorded node is kept as `raw` text when the number of nodes under
  it is not its token's operand count, or when it covers a token that neither an operand
  nor the driver printed (the routine wrote it straight to the emitter).
- Between recorded expressions the builder reads what `PrintC` writes outside the driver:
  `=`, `?:`, `||`, `&&` and `!` (the `Assign`, `Ternary`, `Or`, `And` and `Not` forms of
  the tree rewrites, each as `PrintC::op_spelling` spells it; a recorded operator's token
  is its `op_spelling` too), parentheses, a function name followed by a parenthesized argument
  list, and commas, which make a `list` (the statements a condition runs before its
  test).
- Statements are read from the tokens. A token outside every recorded expression that is
  keyword-coloured and spells `if`, `else`, `while`, `do`, `for`, `switch`, `case`,
  `default`, `try`, `return`, `goto`, `break` or `continue` opens that form; the
  spellings are the profile's (`PrintC::lang`), so a language file over C that respells a
  keyword changes the spelling and not the node, and the tree's `style.keywords` records
  each respelled keyword by its C spelling (a `switch`
  followed by `;` instead of a block is a jump through a table with no recovered target:
  `switch(value);`); braces and
  parentheses are matched over the tokens outside recorded expressions; a statement mark
  that starts at a token gives the end of a `return`, a jump or an expression statement.
  An `if` with its `else if` links is one `if` node: its children are, for the `if` and
  for each link in turn, the condition and the part it guards, then the `else` part when
  there is one. A condition is an expression and a part a `block` or a statement, which
  tells a link from the `else` part; a chain is so one wide node whatever its length.
  Tokens flagged as a declaration are a `decl` (its declared type is the declarator
  without its identifier); a comment token is an `eol_comment` when it follows a token on
  its line by one space, else a `comment`; a line that holds no token is a `blank_line`
  when it is exactly its level's indentation. The lines above the prototype are comments
  (column 0) or `raw`; the prototype is the tokens flagged as such.
- A node's span is the position of its first and last token. A statement's `addresses`
  are the instruction addresses of the ops its tokens name (`opref`), an expression
  node's the address of its own op, both in output units (`output_code_offset`). A leaf's
  `type` is its Varnode's type and a declaration's its declared type. An operator's is
  the type of its op's output when it is the outermost node printed for that op, or the
  right side of the assignment that op prints to its own output (`i = i + 1`: the sum has
  `i`'s type); any other node printed for its parent's op is a part of the parent and has
  no type of its own.

A tree has at most `ExportTree::MAX_LEVELS` = 61 levels (the function node is level 1,
its body block 2, the body's statements 3), so every walk of a tree has a bounded depth
and the `--json` document, in which a node of level `d` is nested `3 + 2d` arrays and
objects deep and its own arrays one more, nests at most 126: inside the limit of the
project's JSON reader (`jsonfmt`, 128) and of `serde_json`'s default (128). The builder
keeps the bound exactly. On the statement side it tracks the level of the statements it
is building: a block's statements are two levels below the statement that owns the block,
an unbraced arm and an `else if` one level, and a statement is built only on a level
below the last (it needs one for its operands); a statement with no room for that fails
to parse and is kept as `raw` lines under the rules below, so the 29th of 29 nested `if`s
is text (an `else if` chain is one node and costs no level per link). On the expression side `clip` cuts each parsed expression: a node on level 61
that has operands of its own becomes a `raw` node holding the text the reference printer
prints for it. The expression parser itself recurses at most 61 calls deep; what needs
more is past the last level and stays text. A chain costs one level whatever its length,
so the bound is met only by real nesting. `insert_cast` clips the cast it writes in the
same way, and the JSON reader refuses a node deeper than 61 levels.

Every item of a block is accepted only if it starts at the column its kind prints at and
the reference printer reproduces its text; otherwise the whole lines it covers are one
`raw` item. Every expression is accepted only if the reference printer reproduces its
text; otherwise its operands are checked one by one and it is `raw` if that does not
help. The finished tree is printed once more and compared with `code`; a difference is
reported as the function's `ctree_error` and no tree is exported. The reasons a function
has no tree are: an output language other than C, a language file over one included (the
statement reader knows C's forms);
the cookie-literal return rewrite edited the text after it was printed; a token that is
not at its recorded position in the text; a prototype that is not one line at column 0;
a body that is not one brace pair; the final comparison. A batch that inserts
pointer-argument casts into the text (`reconcile_pointer_arguments`) wraps the node of
each cast argument in a `cast` node and moves the spans behind it
(`ExportTree::insert_cast`, `FuncDetail::cast_tree_arguments`); if the tree then does
not print back to the edited text it is dropped with that reason.

**Languages.** The tree records its output language (`ExportTree::lang`; the JSON member
`language`). The builder reads each language's statement forms from its profile: the test of
`if`, `while` and `for` is parenthesised when `caps.paren_conditions` says so, a statement ends
with the profile's `kw_semicolon` (Go has none, so a statement ends at its line), Go's `while`
spelling is also its `for` (a header with a `;` is a three-part `for`), and Rust's `loop {` is a
`while` with an empty test. Rust's `match` is a `switch` whose items are `arm` nodes (a pattern
list and a block; the wildcard is text), and its header is bare. An attribute line above the
prototype is an `attribute` node, and a line comment above the prototype or in a block is a
comment node. The printer writes the same forms back, and a form the reader does not cover is
kept as a `raw` node.

The reference printer (`ctreeexport::CPrinter`, the defaults of the `Printer` trait)
prints a tree as follows; it is the builder's check and what `print_c` and
`unlace::unstable::printer` run. Header children print one per line; the prototype is
its `text`; the body's opening brace follows `style.brace_function`. An item of a block
starts a new line at its column (`item_column`): 0 for a label, `style.comment_indent`
for a comment line, the block's indent for a statement, and inside a `switch` one level
for `case`/`default` and blank lines and two for statements. An `eol_comment` is one
space behind the item before it. A `raw` item is a line break and its text. `if` prints
`if (`, the condition, `)`, its comments, then the part it guards: a `block` braced per
`style.brace_ifelse`, a `goto`/`break`/`continue` after one space, any other statement on
the next line one level deeper. For each child after that, `else` starts a line; a
condition follows it as ` if (cond)` with its part, printed the same way (an `else if`
link), and a part is the `else` part: a `block`, or a statement on the next line one
level deeper. `while` and `do`-`while`
print ` (cond)`, or `( true )` when the condition is the constant `true`; `for` prints
`for (init; cond; step)`; `switch` prints `switch(value)` and its block, or
`switch(value);` when it has none; `try` prints `try`, its
block, a space, its header text and the handler block; `return` prints its value after a
space; every simple statement ends in `;`. An operator prints its token around its
children by `form` as `emit_op` does: `binary` pads the token with `spacing` spaces on
each side, before each operand after the first (and its closing token likewise before
the third, for `?:`); a `grouped` chain of `n` operands opens `n - 2` parentheses in
front and closes one after each operand from the second to the one before the last, `prefix` prints the token then
`spacing` spaces, `postsurround` prints the opening token after the first child and the
closing token after the last, `presurround` prints the opening token, the first child,
the closing token, then the second child, and `space` prints only its spacing. A `call`
prints the callee, its opening token, the arguments separated by `sep`, its closing
token; a `list` its children separated by `sep`; a `paren` its child in parentheses; any
other node its `text`.

`print_c_with_ctree` does not change the line width. A caller whose text may be wrapped
(`option maxlinewidth`) suspends it around the call (`PrintC::suspend_line_size`), as
every `--json` render does: the token positions are those of unbroken lines, and the tree
has no node for a line break inside an expression, so wrapped text reports a token that is
not at its recorded position and exports no tree.

Corpus checks (2026-11-26). The harness's tree pass
(`FunctionTestCollection::check_trees`, `Pass::Trees`; the on-request parity test
`exported_trees_print_back_over_the_corpora`) runs every script of `tests/datatests` and
`tests/stages` and, after each `print C`, exports the printed function's tree from a
render with unbroken lines and prints it back: 5,344 functions are printed, 4,871 of them
in C; all 4,871 export a tree that prints back byte for byte; 4,858 trees hold no `raw`
node and 13 hold `raw` lines only above the prototype (132 lines of `structdefs` type
definitions and the `bytearrayc` helper preamble). The
test fails on a tree that prints back differently, on a function without a tree and on a
C `raw` node inside a function body; the other languages' `raw` nodes are counted per
language (`docs/architecture/ctree.md`, section 11).
`crates/unlace/examples/ctree_roundtrip.rs` over `decompile-all --json --ctree` of every
fixture binary in the repository (1,482 binaries, 47,525 functions with code): the
38,332 functions printed in C all have a tree that prints back byte for byte; 38,327 of
those trees hold no `raw` node and five hold nine between them, all of it text nested
past level 61; The 9,193 functions printed in another output language are measured in
section 11 of `docs/architecture/ctree.md`. The example
exits 2 on a document or tree it cannot read, so a run that reads nothing is not a clean
run.


## (unlace) Per-stage attribution of text cleanup removals (`UNLACE_STAGE_DIFF`)

With `UNLACE_STAGE_DIFF` set in the environment, each text-level cleanup stage that
runs after the C text is rendered reports the statement lines it removed or added,
to stderr. The stage diff is a multiset diff of the trimmed, non-blank lines before
and after the stage, so a line the stage moves or rewrites appears once as removed
and once as added, and a repeated line reports its multiplicity. Each line names the
stage and the function's entry address; per stage and direction at most 40 lines
print, then a `note=diff-capped` line gives the full totals. The helper is
`unlace_emit::stagediff` (`p9_emit/stagediff.rs`) and is off by default: with the
variable unset the only cost is one environment lookup per stage.

The stages wired today are the ones main runs on the rendered text: the cookie
literal-return rewrite (`rewrite_cookie_literal_returns`, the `/GS` checker inline),
called from `print_c`, `print_c_with_provenance` and `print_c_with_srcmap`. The
structured printer's own passes that change the rendered text inside
`doc_function_full` are not yet traced, so a statement they drop is not attributed.
Output is unchanged with the variable set.

## (unlace) Part macros (`partmacro`) -- `option partmacro`, default off

With `option partmacro on` (C output; default off), a SUBPIECE that takes a part of an
integer prints as the IDA part macro that names it (`partmacro.rs`, `macro_name`):
`LOBYTE`, `BYTEn` for one byte at byte offset `n`, `LOWORD`/`WORDn` for two bytes,
`HIWORD` for a two-byte part at offset 2 of a four-byte value, `LODWORD` and
`HIDWORD` for four bytes at offset 0 or 4 of an eight-byte value. A part is named only when
its offset is a multiple of its width and it lies inside the value (2, 4 or 8 bytes, a
scalar integer or unknown type, not a float, pointer, bool or aggregate).

Nested parts fold before naming. A SUBPIECE whose input is a SUBPIECE, or a whole-byte
`INT_RIGHT`/`INT_SRIGHT` by a constant, is read from its source with the byte offsets
added, so `LOBYTE(HIWORD(x))` prints `BYTE2(x)` and `(uint1)(x >> 8)` prints `BYTE1(x)`.
A step is taken only when the part still lies inside the value it reads: a byte past the
top of an arithmetic shift keeps its cast, since its bits are sign fill. The fold stops
at the first step that would leave the window, and the macro names the part of the
value it has reached.

A part of an `&`-masked value folds through the mask when the constant keeps every byte the part
reads: `(uint1)((x & 0xff00) >> 8)` reads `BYTE1(x)`, and `LOBYTE(x & 0xffff0000)` is not folded,
since the mask clears the byte. The fold names the masked operand's source, not the masked value, so
a mask whose bytes are all ones in the part is redundant and the source is printed. A mask that
clears any byte of the part keeps the `&`.

The printer pushes the macro as a one-argument function call from
`op_subpiece_ir`, after the struct-member, byte-array and bit-cast arms, so those keep
their own spelling. With the option on, `print_c_recompile_prelude` defines every macro
the naming can produce, each under `#ifndef`, so a `decompile-project` header compiles.
Single-function output carries no definitions; the names are IDA's, so a reader who
knows them can read the text without the header.

The option is off by default because it changes the text of every truncation of a
scalar; the stage and datatest corpora were not measured with it on. Its catalog row is
`crates/unlace-decomp/phases.toml`, and the dispatch arm is
`crates/unlace-decomp/src/p0_knowledge/option_dispatch.rs`.

## (unlace) Budget-stop goto fallback (`budgetgoto`) -- `option budgetgoto`, default off

A per-function budget stop normally leaves the console's `print C` with only the
failure warning and an empty body. With `option budgetgoto on` the stopped function
also prints the blocks it recovered before the cut, as a flat goto body
(`PrintC::emit_flat_goto_body` in `crates/unlace-emit/src/p9_emit/printc/document.rs`).

The body is printed only when all of these hold: the option is on, the function has no
structured tree (`sblocks` is empty), the driver stamped a pipeline failure on the
Funcdata, and at least one basic block exists. The console follows the stopped flow
first (`follow_stopped_flow`), so the blocks are the ones the cut-off drive left.

Each basic block prints as `Block_<index>:` in block-index order. Each op prints its
raw p-code text (the `print raw` form, `funcdata_printraw::render_op_text`) followed
by `;`. A block with one out-edge that does not end in a branch op ends with
`goto Block_<target>;`. Branch ops keep their raw text, so their targets print as
addresses, not as `Block_` labels. Nothing is structured, simplified or typed beyond
what the raw text shows.

The driver's decompile-all path is unchanged: a budget stop there still reports only
the error. With the option off, output is byte-identical to before. The option is a
judgement call (readable partial output versus an empty body), so it ships default off;
its catalog row is `crates/unlace-decomp/phases.toml` and its dispatch is
`crates/unlace-decomp/src/p0_knowledge/option_dispatch.rs`.

## (unlace) Synthetic local renumbering (`renumberlocals`) -- `option renumberlocals`, default off

With `option renumberlocals on`, the printer spells the synthetic locals (the unnamed `v<N>` declarations) again in the order the declarations are collected: the first is `v1`, the next `v2`, and so on with no gaps. A spelling that another identifier of the function holds (a parameter, a recovered name, a global symbol) is skipped. The renumbering runs before the sign plan and the name-keyed collapses, so each later pass sees the new names.

The sole returned local is the exception. The `RETURN` operations of the function name variables; when they name exactly one high and that high is a synthetic local, the local is printed as `result` and is left out of the numbering. Constant returns do not count. If `result` is already taken, the local keeps its `v<N>` spelling.

Only names change; no statement moves. The option is off by default because the spelling is a readability choice, and the corpus was not measured with it on. Implementation: `crates/unlace-emit/src/p9_emit/renumberlocals.rs` (`sole_returned_high`, `renumber_with_result`, `renumber_with_carriers`), called from `PrintC::emit_local_var_decls`. The carrier rule (added with #1243) applies only when the prototype declares no parameter names, so `main(void)` gets `v0` for its `a2`; the first such carrier takes `v0`, and any later carrier keeps its register name.

## Cmov cascade as a switch (`option cmovswitch`, default off)

(unlace `cmovswitch`) A compiler lowers a small dense `switch` to a `cmp`/`cmov` cascade, which
structures as a run of `if (x == K) dst = valK;` tests. With `option cmovswitch on`, C output
prints such a run as one `switch (x) { case K: dst = valK; break; ... }`. The run rules are in
`crates/unlace-structure/src/p8_structure/cmovswitch.rs` (`find_cmov_run`): at least three tests in
one block list, one discriminant, one destination, distinct case values. The printer side is
`crates/unlace-emit/src/p9_emit/printc/cmovswitch.rs`; the first test of a run becomes the
`StmtKind::CmovSwitch` node and the rest become empty sequences, so the list keeps one child per block.
Nothing changes when the option is off.

## fsreadintrin (default off)

A LOAD whose address is the x86 FS or GS register input plus a constant prints as the compiler intrinsic `__readfsqword(0xNN)` (or `__readfsdword`, `__readfsword`, `__readfsbyte` and the `gs` forms for other widths). With the option off (the default) the load keeps the cast form. The rule is in `printc/vnpush.rs` (`fs_read_spelling`). It applies only when the offset is a constant; a non-constant offset keeps the `tlsnames` naming.

## dtorcall (default off)

A call to an Itanium-mangled destructor (`_ZN3DogD1Ev`, `D0`, `D1`, `D2`) prints as a receiver call, `recv->~Dog();`, where the receiver is the first argument. With the option off the callee keeps its mangled spelling. The name is read by `itanium_dtor_class` in `printc/calls.rs`; only a nested name of plain identifiers is taken.
