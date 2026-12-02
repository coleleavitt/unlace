// ExeBench (Hugging Face jordiae/exebench, the *_real splits): C functions from GitHub whose
// only dependencies are system headers, each with ten input/output examples.
//
//   bun theseus/ingest/exebench.ts [--splits test_real,valid_real] [--limit N] [--jobs N] [--no-refs] [--ida-jobs N] [--ghidra-jobs N] [--keep-failed DIR]
//
// Each function is built three ways (gcc -O0, gcc -O2, clang -O2) into a small program: the
// function in its own translation unit (its headers and its definition, with `static` and
// `inline` dropped so it keeps an external symbol and the standard calling convention), linked
// with exec.harness, a C main that replays the IO examples. A case is kept only when that
// program builds and exits 0.
import { copyFileSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, datasetDir, functionSymbols, pool, references, strip, writeManifest } from "./common.ts";

const DATASET = "exebench";
const URL = "https://huggingface.co/datasets/jordiae/exebench/resolve/main";
const VARIANTS = [
  { cc: "gcc", opt: "O0" },
  { cc: "gcc", opt: "O2" },
  { cc: "clang", opt: "O2" },
] as const;
type Variant = (typeof VARIANTS)[number];
/** ExeBench built its functions with gcc 9, whose default was gnu11. */
const STD = "-std=gnu11";
/** How the target builds the harness (theseus/harness/exec.ts); the sanity check builds it the same way. */
const HARNESS_CFLAGS = ["-O0", "-w", "-fno-strict-aliasing"];
/** The function's TU is compiled as ExeBench's gcc 9 did: implicit declarations and loose pointer conversions are warnings. */
const PERMISSIVE: Record<Variant["cc"], string[]> = {
  gcc: ["-fpermissive"],
  clang: ["-Wno-error=implicit-function-declaration", "-Wno-error=implicit-int", "-Wno-error=int-conversion", "-Wno-error=incompatible-pointer-types", "-Wno-error=incompatible-function-pointer-types", "-Wno-error=return-mismatch"],
};
/** libc functions the harness calls: a tested function with one of these names would replace them. */
const HARNESS_LIBC = new Set(["calloc", "exit", "fflush", "fork", "memcpy", "printf", "strcmp", "waitpid"]);
/** Bytes allocated around every input buffer: ExeBench's IO examples let some functions reach past the 32 elements it fills. */
const SLACK = 4096;
/** Relative tolerance for floating-point outputs, as ExeBench's diff_io (math.isclose). */
const FLOAT_TOLERANCE = "1e-9";

// ---- the rows ------------------------------------------------------------------

/** A JSON number, kept as its source text: 64-bit values do not fit a double. */
class Num {
  constructor(readonly src: string) {}
}
type Val = Num | string | boolean | null | Val[] | { [k: string]: Val };

interface IoSpec {
  funargs: string[];
  livein: string[];
  liveout: string[];
  returnvarname: string[];
  typemap: Record<string, string>;
  classmap: Record<string, { type: string; typemap: Record<string, string> }>;
  globals: string[];
}

interface Row {
  split: string;
  index: number;
  path: string;
  fname: string;
  func_def: string;
  real_deps: string;
  real_iospec: IoSpec;
  real_io_pairs: { input: Record<string, Val>; output: Record<string, Val> }[];
}

async function readSplit(split: string): Promise<Row[]> {
  const dir = join(datasetDir(DATASET), "raw", split);
  if (!existsSync(dir)) {
    mkdirSync(dir, { recursive: true });
    const tar = join(dir, `${split}.tar.gz`);
    const got = await run(["curl", "-sfL", "-o", tar, `${URL}/${split}.tar.gz`], { cwd: dir });
    if (!got.ok) throw new Error(`download ${split}: ${got.output}`);
    const unpacked = await run(["tar", "xzf", tar, "-C", dir, "--strip-components=1"], { cwd: dir });
    if (!unpacked.ok) throw new Error(`unpack ${split}: ${unpacked.output}`);
    rmSync(tar);
  }
  const rows: Row[] = [];
  for (const file of readdirSync(dir).filter((f) => f.endsWith(".jsonl.zst")).sort()) {
    const text = await new Response(Bun.spawn(["zstd", "-dc", join(dir, file)]).stdout).text();
    for (const line of text.split("\n")) {
      if (!line.trim()) continue;
      const row = (JSON.parse as any)(line, (_k: string, v: unknown, ctx: { source: string }) => (typeof v === "number" ? new Num(ctx.source) : v)).text;
      rows.push({ ...row, split, index: rows.length });
    }
  }
  return rows;
}

// ---- the IO types ----------------------------------------------------------------

/** ExeBench's scalar types and the C types its wrapper declares for them. */
const SCALARS: Record<string, { c: string; bits: number; signed: boolean; float?: true }> = {
  bool: { c: "_Bool", bits: 1, signed: false },
  int8: { c: "char", bits: 8, signed: true },
  uint8: { c: "unsigned char", bits: 8, signed: false },
  int16: { c: "short", bits: 16, signed: true },
  uint16: { c: "unsigned short", bits: 16, signed: false },
  int32: { c: "int", bits: 32, signed: true },
  uint32: { c: "unsigned int", bits: 32, signed: false },
  int64: { c: "long", bits: 64, signed: true },
  uint64: { c: "unsigned long", bits: 64, signed: false },
  float32: { c: "float", bits: 32, signed: true, float: true },
  float64: { c: "double", bits: 64, signed: true, float: true },
};
type Scalar = { k: "scalar" } & (typeof SCALARS)[string];
type Field = Scalar | { k: "array"; elem: Scalar; n: number };
interface Struct {
  k: "struct";
  c: string;
  fields: [string, Field][];
}
/** A pointer parameter ExeBench typed as a scalar: its wrapper passed the value as the pointer. */
type Ref = { k: "ref"; elem: Scalar };
type Ty = Scalar | Field | Ref | { k: "string" } | { k: "array"; elem: Struct; n: number } | { k: "pointer"; elem: Struct } | Struct;

/** A function or harness ExeBench's data cannot express; the message is the drop reason. */
class Unsupported extends Error {}

function scalar(spec: string): Scalar | undefined {
  const s = SCALARS[spec];
  return s && { k: "scalar", ...s };
}

/**
 * The type a typemap entry names. `decl` is the parameter's declared type, which names
 * the C type of a struct ExeBench only knows as TYPE_n__.
 */
function parseTy(spec: string, io: IoSpec, decl: string | undefined): Ty {
  const s = scalar(spec);
  if (s) return /[*[]/.test(decl ?? "") ? { k: "ref", elem: s } : s;
  if (spec === "string") return { k: "string" };
  const array = spec.match(/^array\((.+)#(\d+)\)$/);
  if (array) {
    const elem = scalar(array[1]!) ?? parseStruct(array[1]!, io, decl);
    return { k: "array", elem, n: Number(array[2]) } as Ty;
  }
  const pointer = spec.match(/^pointer\((.+)\)$/);
  if (pointer) return { k: "pointer", elem: parseStruct(pointer[1]!, io, decl) };
  return parseStruct(spec, io, decl);
}

function parseStruct(spec: string, io: IoSpec, decl: string | undefined): Struct {
  const cls = io.classmap[spec];
  if (cls?.type !== "struct") throw new Unsupported(`type ${spec.replace(/#\d+/, "")}`);
  let c = spec;
  if (!/^(struct|union) \w+$/.test(spec)) {
    // TYPE_n__: the parameter's own type, qualifiers and pointers removed.
    c = (decl ?? "").replace(/\b(const|volatile|restrict|__restrict)\b|\*/g, " ").replace(/\s+/g, " ").trim();
    if (!/^((struct|union) )?\w+$/.test(c)) throw new Unsupported("anonymous struct type");
  }
  if (Object.keys(cls.typemap).join() === "dummy") throw new Unsupported("struct without known fields");
  const fields: [string, Field][] = [];
  for (const [name, ty] of Object.entries(cls.typemap)) {
    const f = scalar(ty) ?? (() => {
      const a = ty.match(/^array\((\w+)#(\d+)\)$/);
      const elem = a && scalar(a[1]!);
      if (!elem) throw new Unsupported(`struct field ${ty.replace(/#\d+/, "")}`);
      return { k: "array" as const, elem, n: Number(a![2]) };
    })();
    fields.push([name, f]);
  }
  return { k: "struct", c, fields };
}

// ---- C text ----------------------------------------------------------------------

function cString(s: string): string {
  let out = '"';
  for (const b of new TextEncoder().encode(s)) {
    out += b >= 0x20 && b < 0x7f && b !== 0x22 && b !== 0x5c && b !== 0x3f ? String.fromCharCode(b) : "\\" + b.toString(8).padStart(3, "0");
  }
  return out + '"';
}

/** A C constant for `v` converted to `t` the way the wrapper's nlohmann::json conversion does. */
function literal(t: Scalar, v: Val | undefined): string {
  if (typeof v === "boolean") return v ? "1" : "0";
  if (v === null && t.float) return '__builtin_nan("")'; // JSON null: a NaN or infinity
  if (!(v instanceof Num)) throw new Unsupported("value of the wrong shape");
  const s = v.src;
  const integer = /^-?\d+$/.test(s);
  if (t.float) return integer ? `${s}.0` : s;
  if (!integer) return `(${t.c})${s}`;
  const n = BigInt(s);
  if (n < -(2n ** 63n) || n >= 2n ** 64n) throw new Unsupported("integer beyond 64 bits");
  const text = n === -(2n ** 63n) ? "(-9223372036854775807LL - 1)" : n >= 2n ** 63n ? `${s}ULL` : n > 2147483647n || n < -2147483648n ? `${s}LL` : s;
  const lo = t.signed ? -(2n ** BigInt(t.bits - 1)) : 0n;
  const hi = t.signed ? 2n ** BigInt(t.bits - 1) : 2n ** BigInt(t.bits);
  return n >= lo && n < hi ? text : `(${t.c})${text}`;
}

function list(v: Val | undefined, n: number): Val[] {
  if (!Array.isArray(v) || v.length !== n) throw new Unsupported("value of the wrong shape");
  return v;
}

function record(v: Val | undefined): Record<string, Val> {
  if (!v || typeof v !== "object" || Array.isArray(v) || v instanceof Num) throw new Unsupported("value of the wrong shape");
  return v;
}

function initializer(t: Scalar, values: Val[]): string {
  return `{ ${values.map((x) => literal(t, x)).join(", ")} }`;
}

/** Statements that store `v` into the struct fields at `lv` ("a0->", "a0[3].", "a0."). */
function setFields(out: string[], lv: string, s: Struct, v: Val | undefined) {
  const r = record(v);
  for (const [name, f] of s.fields) {
    if (!(name in r)) continue;
    if (f.k === "scalar") out.push(`    ${lv}${name} = ${literal(f, r[name])};`);
    else out.push(`    { static const ${f.elem.c} in[${f.n}] = ${initializer(f.elem, list(r[name], f.n))}; for (int i = 0; i < ${f.n}; i++) ${lv}${name}[i] = in[i]; }`);
  }
}

/** Declare `v` holding the input value `val` of type `t`. */
function declare(out: string[], v: string, t: Ty, val: Val | undefined) {
  switch (t.k) {
    case "scalar":
      out.push(`    ${t.c} ${v} = ${literal(t, val)};`);
      return;
    case "ref": {
      // ExeBench passed the value itself as the pointer, so 0 was NULL; any other value
      // was never dereferenced (it would have crashed) and gets a cell holding the value.
      const x = literal(t.elem, val);
      if (x === "0") out.push(`    ${t.elem.c} *${v} = 0;`);
      else out.push(`    static const ${t.elem.c} ${v}_in[1] = { ${x} };`, `    ${t.elem.c} *${v} = eb_dup(${v}_in, sizeof ${v}_in);`);
      return;
    }
    case "string":
      if (typeof val !== "string") throw new Unsupported("value of the wrong shape");
      out.push(`    char *${v} = eb_dup(${cString(val)}, ${new TextEncoder().encode(val).length + 1});`);
      return;
    case "array":
      if (t.elem.k === "scalar") {
        out.push(`    static const ${t.elem.c} ${v}_in[${t.n}] = ${initializer(t.elem, list(val, t.n))};`);
        out.push(`    ${t.elem.c} *${v} = eb_dup(${v}_in, sizeof ${v}_in);`);
      } else {
        out.push(`    ${t.elem.c} *${v} = eb_alloc(${t.n} * sizeof *${v});`);
        list(val, t.n).forEach((x, j) => setFields(out, `${v}[${j}].`, t.elem as Struct, x));
      }
      return;
    case "pointer":
      out.push(`    ${t.elem.c} *${v} = eb_alloc(sizeof *${v});`);
      setFields(out, `${v}->`, t.elem, val);
      return;
    case "struct":
      out.push(`    ${t.c} ${v} = { 0 };`);
      setFields(out, `${v}.`, t, val);
      return;
  }
}

function checkScalar(out: string[], label: string, t: Scalar, expr: string, want: Val | undefined) {
  if (t.float) out.push(`    eb_flt("${label}", -1, ${expr}, ${literal(t, want)});`);
  else out.push(`    eb_int("${label}", -1, ${expr} == ${literal(t, want)}, ${expr}, ${literal(t, want)});`);
}

function checkArray(out: string[], label: string, t: Scalar, n: number, expr: string, want: Val | undefined) {
  const body = t.float ? `eb_flt("${label}", i, ${expr}[i], want[i])` : `eb_int("${label}", i, ${expr}[i] == want[i], ${expr}[i], want[i])`;
  out.push(`    { static const ${t.c} want[${n}] = ${initializer(t, list(want, n))}; for (int i = 0; i < ${n}; i++) ${body}; }`);
}

function checkFields(out: string[], label: string, s: Struct, lv: string, want: Val | undefined) {
  const r = record(want);
  for (const [name, f] of s.fields) {
    if (!(name in r)) continue;
    if (f.k === "scalar") checkScalar(out, `${label}.${name}`, f, `${lv}${name}`, r[name]);
    else checkArray(out, `${label}.${name}`, f.elem, f.n, `${lv}${name}`, r[name]);
  }
}

/** Compare `expr`, of type `t`, with the expected output `want`. */
function check(out: string[], label: string, t: Ty, expr: string, want: Val | undefined) {
  switch (t.k) {
    case "scalar":
      return checkScalar(out, label, t, expr, want);
    case "ref": {
      const inner: string[] = [];
      checkScalar(inner, label, t.elem, `${expr}[0]`, want);
      return void out.push(`    if (${expr})`, `  ${inner[0]}`);
    }
    case "string":
      if (typeof want !== "string") throw new Unsupported("value of the wrong shape");
      return void out.push(`    eb_str("${label}", ${expr}, ${cString(want)});`);
    case "array":
      if (t.elem.k === "scalar") return checkArray(out, label, t.elem, t.n, expr, want);
      list(want, t.n).forEach((x, j) => checkFields(out, `${label}[${j}]`, t.elem as Struct, `${expr}[${j}].`, x));
      return;
    case "pointer":
      return checkFields(out, label, t.elem, `${expr}->`, want);
    case "struct":
      return checkFields(out, label, t, `${expr}.`, want);
  }
}

/**
 * The harness's own helpers. It includes no header beyond the function's context and binds
 * the libc functions it needs under other names, so neither the context nor the tested
 * function's prototype can conflict with them.
 */
const PRELUDE = `extern void *eb_calloc(unsigned long, unsigned long) __asm__("calloc");
extern void *eb_memcpy(void *, const void *, unsigned long) __asm__("memcpy");
extern int eb_strcmp(const char *, const char *) __asm__("strcmp");
extern int eb_printf(const char *, ...) __asm__("printf");
extern void eb_exit(int) __asm__("exit");
extern int eb_fflush(void *) __asm__("fflush");
extern int eb_fork(void) __asm__("fork");
extern int eb_waitpid(int, int *, int) __asm__("waitpid");

static int eb_pair, eb_failed;

static void eb_bad(const char *what, int i)
{
  eb_failed = 1;
  if (i < 0)
    eb_printf("pair %d: %s: ", eb_pair, what);
  else
    eb_printf("pair %d: %s[%d]: ", eb_pair, what, i);
}

static void eb_int(const char *what, int i, int ok, long long got, long long want)
{
  if (ok)
    return;
  eb_bad(what, i);
  eb_printf("got %lld, expected %lld\\n", got, want);
}

/* ExeBench's tolerance (math.isclose); a NaN expected value stands for JSON null, any NaN or infinity. */
static void eb_flt(const char *what, int i, double got, double want)
{
  double d = got > want ? got - want : want - got;
  double g = got < 0 ? -got : got, w = want < 0 ? -want : want;
  if (want != want ? !__builtin_isfinite(got) : got == want || d <= ${FLOAT_TOLERANCE} * (g > w ? g : w))
    return;
  eb_bad(what, i);
  eb_printf("got %.17g, expected %.17g\\n", got, want);
}

static void eb_str(const char *what, const char *got, const char *want)
{
  if (got && eb_strcmp(got, want) == 0)
    return;
  eb_bad(what, -1);
  eb_printf("got \\"%s\\", expected \\"%s\\"\\n", got ? got : "(null)", want);
}

/* Zeroed memory with EB_SLACK bytes to spare on each side (the ingest's ASan check builds with 0). */
#ifndef EB_SLACK
#define EB_SLACK ${SLACK}
#endif
static void *eb_alloc(unsigned long n)
{
  return (char *)eb_calloc(1, n + 2 * EB_SLACK) + EB_SLACK;
}

static void *eb_dup(const void *p, unsigned long n)
{
  return eb_memcpy(eb_alloc(n), p, n);
}

/* Each example runs in its own process, as ExeBench ran them: static state starts fresh. */
static void eb_example(int pair);

int main(void)
{
  int failed = 0;
  for (int pair = 0; pair < EB_PAIRS; pair++) {
    eb_fflush(0);
    int pid = eb_fork(), status = 0;
    if (pid == 0) {
      eb_pair = pair;
      eb_example(pair);
      eb_exit(eb_failed);
    }
    if (pid < 0 || eb_waitpid(pid, &status, 0) != pid || status != 0) {
      if (pid > 0 && (status & 0x7f))
        eb_printf("pair %d: killed by signal %d\\n", pair, status & 0x7f);
      failed = 1;
    }
  }
  return failed;
}
`;

// ---- one function ------------------------------------------------------------------

interface Plan {
  row: Row;
  context: string;
  source: string;
  /** The function's translation unit: the context and the definition with an external symbol. */
  unit: string;
  harness: string;
  features: Record<string, boolean>;
}

/** The function's head (everything before the body) and its parameter declarations. */
function splitHead(def: string, fname: string): { head: string; params: string[] } {
  let depth = 0;
  let open = -1;
  let params: string[] = [];
  for (let i = 0; i < def.length; i++) {
    const ch = def[i];
    if (ch === "(") {
      if (depth === 0 && open < 0 && new RegExp(`\\b${fname}\\s*$`).test(def.slice(0, i))) open = i;
      depth++;
    } else if (ch === ")") {
      depth--;
      if (depth === 0 && open >= 0 && params.length === 0) params = splitTop(def.slice(open + 1, i));
    } else if (ch === "{" && depth === 0) return { head: def.slice(0, i), params };
  }
  throw new Unsupported("no function body");
}

function splitTop(s: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < s.length; i++) {
    if ("([".includes(s[i]!)) depth++;
    else if (")]".includes(s[i]!)) depth--;
    else if (s[i] === "," && depth === 0) {
      out.push(s.slice(start, i).trim());
      start = i + 1;
    }
  }
  out.push(s.slice(start).trim());
  return out;
}

function plan(row: Row): Plan {
  const io = row.real_iospec;
  const fname = row.fname;
  if (HARNESS_LIBC.has(fname)) throw new Unsupported("name of a libc function the harness calls");
  // The scraper left line markers (# 98 "/scratch/...") in some definitions.
  const source = row.func_def.replace(/^[ \t]*#[ \t]*\d+[ \t]+"[^"\n]*"[^\n]*\n/gm, "");
  const context = row.real_deps.replace(/^# 1\s*$/m, "").trim() + "\n";
  const { head, params } = splitHead(source, fname);
  const body = source.slice(head.length);
  if (/^\{\s*\}$/.test(body.trim())) throw new Unsupported("empty body");
  if (io.returnvarname.length && !/\breturn\b/.test(body)) throw new Unsupported("returns a value without a return statement");
  const outer = head.replace(/\b(static|inline|__inline__|__inline|extern)\b\s*/g, "");
  const pairs = row.real_io_pairs;
  if (!pairs?.length) throw new Unsupported("no IO pairs");
  if (io.livein.join() !== io.funargs.join() || pairs.some((p) => io.funargs.some((a) => !(a in p.input)))) throw new Unsupported("inputs are not the parameters");

  const tys = new Map<string, Ty>();
  io.funargs.forEach((a, k) => tys.set(a, parseTy(io.typemap[a]!, io, params[k]?.replace(new RegExp(`\\b${a}\\b`), ""))));
  const ret = io.returnvarname[0];
  if (ret) tys.set(ret, parseTy(io.typemap[ret]!, io, head.slice(0, head.lastIndexOf(fname))));

  const out: string[] = [];
  const args = io.funargs.map((a, k) => (["scalar", "struct"].includes(tys.get(a)!.k) ? `a${k}` : `(void *)a${k}`));
  let checks = 0;
  pairs.forEach((p, i) => {
    out.push(`  case ${i}: {`);
    io.funargs.forEach((a, k) => declare(out, `a${k}`, tys.get(a)!, p.input[a]));
    const call = `eb_fn(${args.join(", ")})`;
    const rt = ret && tys.get(ret)!;
    // A pointer ExeBench typed as a scalar was recorded truncated: nothing to compare.
    if (!rt || rt.k === "ref") out.push(`    ${call};`);
    else if (rt.k === "scalar") out.push(`    ${rt.c} r = ${call};`);
    else if (rt.k === "string") out.push(`    const char *r = (const char *)${call};`);
    else if (rt.k === "array" && rt.elem.k === "scalar") out.push(`    const ${rt.elem.c} *r = (const ${rt.elem.c} *)${call};`);
    else out.push(`    __auto_type r = ${call};`);
    const before = out.length;
    for (const [name, want] of Object.entries(p.output)) {
      if (io.globals.includes(name)) continue; // macros and errno, not the function's output
      if (name === ret) {
        if (rt && rt.k !== "ref") check(out, "return", rt, "r", want);
      } else if (tys.has(name)) check(out, name, tys.get(name)!, `a${io.funargs.indexOf(name)}`, want);
      else throw new Unsupported("output that is not a parameter");
    }
    checks += out.length - before;
    out.push("    break;", "  }");
  });
  if (!checks) throw new Unsupported("no output to check");
  const harness = [
    `/* ExeBench ${row.split} #${row.index}: ${fname}, checked against its ${pairs.length} IO examples. */`,
    context,
    `${outer.trim()};`,
    "",
    `#define EB_PAIRS ${pairs.length}`,
    PRELUDE,
    "static void eb_example(int pair)",
    "{",
    `  __typeof__(${fname}) *volatile eb_fn = ${fname};`,
    "  switch (pair) {",
    ...out,
    "  }",
    "}",
    "",
  ].join("\n");

  const types = [...tys.values()];
  const kinds = (t: Ty): string[] => (t.k === "array" ? ["array", ...kinds(t.elem)] : t.k === "pointer" ? ["struct"] : t.k === "scalar" ? [t.float ? "float" : "int"] : [t.k]);
  const all = new Set(types.flatMap(kinds));
  const code = body.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*|"(\\.|[^"\\\n])*"|'(\\.|[^'\\\n])*'/g, " ");
  return {
    row,
    context,
    source,
    unit: `${context}\n${outer}${body}\n`,
    harness,
    features: {
      [`split_${row.split}`]: true,
      has_loop: /\b(for|while)\s*\(|\bdo\b/.test(code),
      has_switch: /\bswitch\s*\(/.test(code),
      has_float: all.has("float") || /\b(float|double)\b/.test(head + code),
      has_string_arg: all.has("string"),
      has_array_arg: all.has("array"),
      has_struct_arg: all.has("struct"),
      returns_value: !!ret,
    },
  };
}

// ---- building ------------------------------------------------------------------------

interface Built {
  binary: string;
  unstripped: string;
  address: string;
  size: number;
  callsLibc: boolean;
}

/**
 * The program for one variant, if it builds and passes its IO examples; else the reason.
 * With `keep`, a failed build's sources and messages stay in keep/<base>.
 */
async function build(p: Plan, v: Variant, base: string, bin: string, keep: string | undefined): Promise<Built | string> {
  const work = mkdtempSync(join(tmpdir(), "theseus-exebench-"));
  let failed = true;
  const log: string[] = [];
  try {
    const fname = p.row.fname;
    writeFileSync(join(work, `${fname}.c`), p.unit);
    writeFileSync(join(work, "harness.c"), p.harness);
    const cc = async (args: string[]) => {
      const r = await run([v.cc, STD, `-${v.opt}`, "-w", ...args], { cwd: work, tail: 20 });
      log.push(r.output);
      return r;
    };
    const fn = await cc([...PERMISSIVE[v.cc], "-c", `${fname}.c`, "-o", "fn.o"]);
    if (!fn.ok) return `function does not compile (${v.cc})`;
    const h = await run(["cc", "-c", ...HARNESS_CFLAGS, "harness.c", "-o", "harness.o"], { cwd: work, tail: 20 });
    log.push(h.output);
    if (!h.ok) return "harness does not compile";
    const link = await cc(["fn.o", "harness.o", "-o", "program", "-lm"]);
    if (!link.ok) return "does not link";
    const res = await runExamples("./program", work, 10);
    log.push(res.output);
    if (res.code !== 0) {
      const why = res.code === 137 ? "timeout" : / got /.test(res.output) ? "wrong output" : "crash";
      return (await touchesOutside(p)) ? `${why}, touches memory outside its inputs (ASan)` : why;
    }
    if (!(await strip(join(work, "program"), join(work, "program.stripped")))) return "strip failed";
    const unstripped = join(bin, base);
    const binary = `${unstripped}.stripped`;
    install(join(work, "program"), unstripped);
    if (install(join(work, "program.stripped"), binary)) {
      // A changed binary invalidates the reference decompilers' output for its old bytes.
      for (const ext of ["ida.json", "ghidra.json", "addrs"]) rmSync(join(bin, "..", "refs", `${basename(binary)}.${ext}`), { force: true });
    }
    const address = (await functionSymbols(unstripped)).get(fname);
    const sym = await run(["nm", "-S", "--defined-only", unstripped], { cwd: work, tail: 1_000_000 });
    const size = sym.output.split("\n").map((l) => l.split(/\s+/)).find((f) => f[3] === fname && /^[Tt]$/.test(f[2]!));
    if (!address || !size) return "no symbol";
    const undef = await run(["nm", "-u", "fn.o"], { cwd: work, tail: 1000 });
    const callsLibc = undef.output.split("\n").some((l) => /\bU\s+(?!_GLOBAL_OFFSET_TABLE_|__stack_chk_fail)\S+/.test(l));
    failed = false;
    return { binary, unstripped, address, size: parseInt(size[1]!, 16), callsLibc };
  } finally {
    if (failed && keep) {
      writeFileSync(join(work, "log.txt"), log.join("\n"));
      rmSync(join(keep, base), { recursive: true, force: true });
      cpSync(work, join(keep, base), { recursive: true });
    }
    rmSync(work, { recursive: true, force: true });
  }
}

/** Copy `from` to `to` unless `to` already holds the same bytes; whether it copied. */
function install(from: string, to: string): boolean {
  if (existsSync(to) && readFileSync(from).equals(readFileSync(to))) return false;
  copyFileSync(from, to);
  return true;
}

/** Run a harness program. `timeout` signals its whole process group, the examples' child processes too. */
async function runExamples(exe: string, cwd: string, seconds: number): Promise<{ code: number; output: string }> {
  const proc = Bun.spawn(["timeout", "-s", "KILL", String(seconds), exe], { cwd, stdout: "pipe", stderr: "pipe" });
  const [out, err] = await Promise.all([new Response(proc.stdout).text(), new Response(proc.stderr).text()]);
  return { code: await proc.exited, output: out + err };
}

/**
 * Whether the function, run on its examples, reads or writes outside the inputs it was
 * given. ExeBench recorded such outputs from whatever its own wrapper's heap held there,
 * so no harness can reproduce them; this check names the reason for those drops.
 */
const asanVerdicts = new Map<Plan, Promise<boolean>>();
function touchesOutside(p: Plan): Promise<boolean> {
  let verdict = asanVerdicts.get(p);
  if (!verdict) asanVerdicts.set(p, (verdict = asanCheck(p)));
  return verdict;
}

async function asanCheck(p: Plan): Promise<boolean> {
  const work = mkdtempSync(join(tmpdir(), "theseus-exebench-asan-"));
  try {
    writeFileSync(join(work, "fn.c"), p.unit);
    writeFileSync(join(work, "harness.c"), p.harness);
    const built = await run(["gcc", STD, "-O0", "-w", ...PERMISSIVE.gcc, "-fsanitize=address", "-DEB_SLACK=0", "fn.c", "harness.c", "-o", "asan", "-lm"], { cwd: work });
    // A stack overflow is runaway recursion (a function named modf calling __builtin_modf), not a stray access.
    return built.ok && /ERROR: AddressSanitizer: (?!stack-overflow)/.test((await runExamples("./asan", work, 60)).output);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

function sizeClass(n: number): string {
  return n < 64 ? "size_small" : n < 256 ? "size_medium" : "size_large";
}

// ---- main ---------------------------------------------------------------------------

function arg(name: string): string | undefined {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

async function main() {
  const splits = (arg("--splits") ?? "test_real,valid_real").split(",");
  const limit = Number(arg("--limit") ?? Infinity);
  const jobs = Number(arg("--jobs") ?? 16);
  const keep = arg("--keep-failed");
  if (keep) mkdirSync(keep, { recursive: true });
  const dir = datasetDir(DATASET);
  const bin = join(dir, "bin");
  mkdirSync(bin, { recursive: true });

  const drops = new Map<string, number>();
  const drop = (reason: string, n = 1) => drops.set(reason, (drops.get(reason) ?? 0) + n);
  const plans: Plan[] = [];
  const seen = new Set<string>();
  for (const split of splits) {
    for (const row of (await readSplit(split)).slice(0, limit)) {
      const key = row.func_def.replace(/\s+/g, " ");
      if (seen.has(key)) {
        drop("duplicate of an earlier function");
        continue;
      }
      seen.add(key);
      try {
        plans.push(plan(row));
      } catch (e) {
        if (!(e instanceof Unsupported)) throw e;
        drop(e.message);
      }
    }
  }
  console.log(`${plans.length} functions to build`);

  const t0 = Date.now();
  const work = plans.flatMap((p) => VARIANTS.map((v) => ({ p, v })));
  let done = 0;
  const built = await pool(work, jobs, async ({ p, v }) => {
    const base = `${p.row.split}-${String(p.row.index).padStart(4, "0")}-${p.row.fname}.${v.cc}-${v.opt}`;
    const b = await build(p, v, base, bin, keep);
    if (++done % 500 === 0) console.log(`  built ${done}/${work.length}`);
    if (typeof b === "string") {
      drop(`${v.cc}-${v.opt}: ${b}`);
      return undefined;
    }
    const c: CorpusCase = {
      id: `${DATASET}/${base}`,
      dataset: DATASET,
      binary: b.binary,
      unstripped: b.unstripped,
      address: b.address,
      function: p.row.fname,
      language: "c",
      compiler: v.cc,
      opt: v.opt,
      size: b.size,
      source: p.source,
      context: p.context,
      exec: { harness: p.harness, timeout_ms: 10_000 },
      features: Object.fromEntries(
        Object.entries({
          [`dataset_${DATASET}`]: true,
          lang_c: true,
          [`compiler_${v.cc}`]: true,
          [`opt_${v.opt}`]: true,
          [sizeClass(b.size)]: true,
          calls_libc: b.callsLibc,
          ...p.features,
        }).filter(([, on]) => on),
      ),
    };
    return c;
  });
  const cases = built.filter((c): c is CorpusCase => !!c);
  // Binaries of earlier runs that this run did not keep. A --limit run keeps the rest: a binary
  // rebuilt where none was has no references it can trust, so removing them would cost a full refs pass.
  if (limit === Infinity) {
    const kept = new Set(cases.flatMap((c) => [basename(c.binary), basename(c.unstripped!)]));
    for (const f of readdirSync(bin)) if (!kept.has(f)) rmSync(join(bin, f));
  }
  console.log(`built in ${((Date.now() - t0) / 1000).toFixed(0)} s`);
  console.log(`wrote ${writeManifest(DATASET, cases)}: ${cases.length} cases`);
  report(cases, drops);

  if (process.argv.includes("--no-refs")) return;
  // One binary per case. IDA runs once per binary; Ghidra's one JVM per call works through
  // its binaries in turn, so they are split over several calls run side by side.
  const t1 = Date.now();
  const refJobs = cases.map((c) => ({ binary: c.binary, addresses: [c.address] }));
  const ghidraRuns = Number(arg("--ghidra-jobs") ?? 4);
  const ghidra = await Promise.all([
    ...Array.from({ length: ghidraRuns }, (_, k) => references(DATASET, refJobs.filter((_, i) => i % ghidraRuns === k), { ida: false })),
    references(DATASET, refJobs, { ghidra: false, idaParallel: Number(arg("--ida-jobs") ?? 8) }),
  ]);
  const ida = ghidra.pop()!;
  for (const c of cases) c.refs = { ida: ida.get(c.binary)?.ida, ghidra: ghidra.find((m) => m.has(c.binary))?.get(c.binary)?.ghidra };
  console.log(`references in ${((Date.now() - t1) / 1000).toFixed(0)} s: ${cases.filter((c) => c.refs?.ida).length} with IDA, ${cases.filter((c) => c.refs?.ghidra).length} with Ghidra`);
  writeManifest(DATASET, cases);
}

function report(cases: CorpusCase[], drops: Map<string, number>) {
  const count = new Map<string, number>();
  for (const c of cases) {
    const split = Object.keys(c.features).find((f) => f.startsWith("split_"))!.slice(6);
    const k = `${split} ${c.compiler}-${c.opt}`;
    count.set(k, (count.get(k) ?? 0) + 1);
  }
  for (const [k, n] of [...count].sort()) console.log(`  kept ${k}: ${n}`);
  for (const [k, n] of [...drops].sort((a, b) => b[1] - a[1])) console.log(`  dropped ${n}: ${k}`);
}

await main();
