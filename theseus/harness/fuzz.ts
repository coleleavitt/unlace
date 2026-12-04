// The differential fuzzing oracle, after Decompile-Diverge (arXiv 2609.05370) and
// SymDec (2611.18892): about 5% of decompiled functions that pass their dataset's
// tests still compute something different from the original on other inputs.
//
// For a case with source and a test harness, one program links the ORIGINAL
// function compiled from the source (as the dataset's ingest built it, renamed
// fz_orig_<name>) and unlace's recompiled function (exec.ts's buildUnit, the unit
// the tests link), and fuzz.c calls both on many inputs, each call in its own
// child process with a CPU time limit, comparing the return value, every buffer
// argument with guard bytes around it, the returned pointer's target and what the
// call prints.
//
// The parameter types come from the compiler: a probe function with the source's
// own parameter list classifies each parameter with _Generic and prints the result
// into its assembly. Supported: integer scalars of every width and signedness,
// bool, char, float, double, long double; pointers to scalars and void, each given
// its own buffer (a char buffer holds a NUL-terminated string, an exact one for a
// const char *; other buffers hold FZ_ELEMS elements, and an integer argument
// that may be their count is mostly drawn from 0..FZ_ELEMS); pointers to arrays of
// scalars (`int m[][3]`, FZ_ELEMS rows); pointers to structs and unions, as buffers
// of FZ_ELEMS structs' bytes (a struct that holds pointers runs only on inputs that
// leave them valid, which are few); arrays of pointers to such buffers
// (`char **words`, `int **grid`, an output slot `int **out`); a returned pointer or
// pointer to pointers (to structs: their bytes), compared by where it points and what
// it points to (a buffer in the globals too: `static char res[50]; ... return res;`).
// Skipped: structs and unions passed or returned by value, pointers to functions or
// incomplete types, deeper pointers, variadic functions, and a function whose original
// writes globals besides a buffer it returns (an output nothing compares).
//
// Inputs: the arguments the dataset's own tests pass (recorded by linking the test
// harness with a recorder in place of the function), boundary values (among them the
// source's own integer and floating-point literals and their neighbours, and its
// strings and characters as a dictionary for strings), mutations of the test inputs,
// then random values; a fixed seed per case. Undefined behaviour
// makes a divergence meaningless, so every input first runs through the original
// built with -fsanitize=undefined,address,float-cast-overflow -fno-sanitize-recover:
// an input it reports (or that runs past the time limit) is dropped and counted.
// A divergent input is also run through a second build of the original (the other
// compiler, another -O level); if the two builds of the original disagree, the
// result depends on something the sanitizers do not see (an uninitialized read)
// and the input is dropped as unstable. A decompiled function that crashes where the
// original returns is run again with eight times the stack: recursion as deep as the
// original's needs more stack when the decompiled function's frames are larger.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "theseus";
import type { CorpusCase, HarnessTest } from "./corpus.ts";
import { buildUnit, type ExecResult, type Unit } from "./exec.ts";

const DRIVER = join(import.meta.dir, "fuzz.c");

export interface FuzzResult {
  status: "same" | "diverges" | "skipped";
  /** For diverges, what differed on the first divergent input: return_value, buffer_<param>, crash, hang or output. */
  label?: string;
  /** The first divergent input and both results, or why the case was skipped, then the counts. */
  detail: string;
  stats?: FuzzStats;
}

export interface FuzzStats {
  /** Inputs generated and run through the sanitized original. */
  generated: number;
  /** Of those, dropped: a sanitizer report, a timeout. */
  sanitizer: number;
  timeout: number;
  /** Inputs from the dataset's tests among the kept ones. */
  seeds: number;
  /** Kept inputs compared, and their outcomes. */
  compared: number;
  same: number;
  diverged: number;
  /** Of the divergent inputs, those with a NaN or an infinity among their floating-point arguments. */
  nan: number;
  unstable: number;
  /** Sanitizer reports by kind. */
  sanitizerKinds: Record<string, number>;
  /** Divergent inputs by label. */
  labels: Record<string, number>;
  seconds: number;
}

/** The scalar kinds, in fuzz.c's order: the C type, the fz_val member. */
const KINDS: [string, string, string][] = [
  ["FZ_VOID", "void", "p"],
  ["FZ_BOOL", "_Bool", "b"],
  ["FZ_CHAR", "char", "c"],
  ["FZ_SCHAR", "signed char", "sc"],
  ["FZ_UCHAR", "unsigned char", "uc"],
  ["FZ_SHORT", "short", "s"],
  ["FZ_USHORT", "unsigned short", "us"],
  ["FZ_INT", "int", "i"],
  ["FZ_UINT", "unsigned int", "u"],
  ["FZ_LONG", "long", "l"],
  ["FZ_ULONG", "unsigned long", "ul"],
  ["FZ_LLONG", "long long", "ll"],
  ["FZ_ULLONG", "unsigned long long", "ull"],
  ["FZ_FLOAT", "float", "f"],
  ["FZ_DOUBLE", "double", "d"],
  ["FZ_LDOUBLE", "long double", "ld"],
];
const FLOAT = 13;
/** fuzz.c's FZ_ELEMS: the rows a pointer to arrays gets. */
const FZ_ELEMS = 64;

// ---- the function's definition in its source ---------------------------------------

/** `src` with comments and the contents of string and character literals blanked, offsets kept. */
function mask(src: string): string {
  return src.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'/g, (m) => (m.startsWith("/") ? m.replace(/[^\n]/g, " ") : m[0] + m.slice(1, -1).replace(/[^\n]/g, " ") + m[m.length - 1]));
}

interface Definition {
  /** Where the head starts and the body's `{` is, in the source. */
  start: number;
  body: number;
  /** The head's text from the source (return type, name, parameters, K&R declarations). */
  head: string;
  /** The parameters' declarations and names. */
  params: { decl: string; name: string }[];
  /** An old-style (K&R) definition: its float parameters arrive as double. */
  kr: boolean;
  variadic: boolean;
}

function splitTop(s: string): string[] {
  const out: string[] = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < s.length; i++) {
    if ("([{".includes(s[i]!)) depth++;
    else if (")]}".includes(s[i]!)) depth--;
    else if (s[i] === "," && depth === 0) {
      out.push(s.slice(start, i).trim());
      start = i + 1;
    }
  }
  out.push(s.slice(start).trim());
  return out.filter(Boolean);
}

/** The name a parameter declaration declares: `int (*cmp)(int)` names cmp, `int a[]` names a. */
function paramName(decl: string): string | undefined {
  const fp = decl.match(/\(\s*\*+\s*(?:const\s+)?([A-Za-z_]\w*)\s*\)/);
  if (fp) return fp[1];
  return decl.replace(/\[[^\]]*\]/g, " ").match(/([A-Za-z_]\w*)\s*$/)?.[1];
}

/** The top-level definition of function `name` in `src`. */
export function findDefinition(src: string, name: string): Definition | undefined {
  const m = mask(src);
  // Brace depth at every offset, and where each top-level declaration starts.
  const depth = new Int32Array(m.length + 1);
  const starts: number[] = [0];
  let d = 0;
  for (let i = 0; i < m.length; i++) {
    const ch = m[i];
    depth[i] = d;
    if (d === 0 && ch === "#" && /^\s*$/.test(m.slice(starts[starts.length - 1]!, i))) {
      while (i < m.length && !(m[i] === "\n" && m[i - 1] !== "\\")) depth[++i] = 0;
      starts.push(i + 1);
    } else if (ch === "{") d++;
    else if (ch === "}") {
      if (--d === 0) starts.push(i + 1);
    } else if (ch === ";" && d === 0) starts.push(i + 1);
  }
  const attributes = /__attribute__\s*\(\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)\)/g;
  for (const hit of m.matchAll(new RegExp(`\\b${name}\\s*\\(`, "g"))) {
    if (depth[hit.index!] !== 0) continue;
    const open = hit.index! + hit[0].length - 1;
    let close = open;
    for (let p = 0; close < m.length; close++) {
      if (m[close] === "(") p++;
      else if (m[close] === ")" && --p === 0) break;
    }
    const brace = m.indexOf("{", close);
    if (brace < 0) continue;
    const rest = m.slice(close + 1, brace).replace(attributes, " ").trim();
    // A prototype ends in `;` right after its parameters; K&R declarations each end in `;`.
    if (rest.startsWith(";") || /[{}()]/.test(rest.replace(/\(\s*\*\s*\w+\s*\)\s*\([^()]*\)/g, ""))) continue;
    if (rest && !rest.endsWith(";")) continue;
    const kr = rest.length > 0;
    const start = starts.filter((s) => s <= hit.index!).pop()!;
    const parts = splitTop(src.slice(open + 1, close));
    const variadic = parts.includes("...");
    const decls = kr || (parts.length === 1 && parts[0] === "void") ? [] : parts.filter((p) => p !== "...");
    const params = kr ? parts.map((p) => ({ decl: p, name: p })) : decls.map((decl) => ({ decl, name: paramName(decl) ?? "" }));
    return { start, body: brace, head: src.slice(start, brace), params, kr, variadic };
  }
  return undefined;
}

// ---- the parameters' types, from the compiler -----------------------------------------

interface Param {
  name: string;
  decl: string;
  /** fuzz.c's kind: the scalar's, or a buffer's element kind (0: void, bytes). */
  kind: number;
  buffer: boolean;
  constant: boolean;
  /** A pointer to arrays of this many elements (`int m[][3]`), or to a struct or union of this many bytes (kind 0): the buffer holds that many times FZ_ELEMS. */
  rowElems?: number;
  /** An array of pointers, each to its own buffer of `kind` (`char **`, `int *rows[]`). */
  ptrs?: boolean;
}

interface Plan {
  params: Param[];
  /** The return's kind (0: void); for a pointer, of what it points to (0: void). */
  ret: number;
  /** 0: the return is a scalar or void; 1: a pointer to `ret`; 2: a pointer to pointers to `ret`. */
  retPtr: number;
  kr: boolean;
}

/** `_Generic` arms mapping each scalar type, through `wrap` (e.g. `T *`), to its kind. */
function arms(wrap: (t: string) => string, value: (k: number) => number = (k) => k): string {
  return KINDS.slice(1).map(([, t], i) => `${wrap(t)}: ${value(i + 1)}`).join(", ");
}

const QUALS = ["", "const ", "volatile ", "const volatile "];
/** Every qualification of a pointer to `T` (with void), and of a pointer to pointers to `T`. */
const pointerTo = (value: (k: number) => number = (k) => k, depth = 1) => {
  const stars = (t: string, q: string) => (depth === 1 ? `${q}${t} *` : depth === 2 ? `${q}${t} **, ${q}${t} *const *` : `${q}${t} ***`);
  const pair = (t: string, q: string, v: number) => stars(t, q).split(", ").map((s) => `${s}: ${v}`).join(", ");
  return [...QUALS.map((q) => KINDS.slice(1).map(([, t], i) => pair(t, q, value(i + 1))).join(", ")), ...QUALS.map((q) => pair("void", q, value(0)))].join(", ");
};

/** `head` renamed to the probe's name, made external. */
function probeHead(def: Definition, name: string): string {
  return def.head.replace(new RegExp(`\\b${name}(\\s*\\()`), "fz_probe_fn$1").replace(/\b(static|inline|__inline__|__inline|extern)\b/g, " ");
}

/**
 * The probe: a function with the source's parameter list (its head copied, renamed)
 * whose body classifies each parameter and the return type with _Generic, as
 * constants printed into its assembly.
 */
function probeSource(def: Definition, name: string): string {
  const scalar = (x: string) => `_Generic((${x}), ${arms((t) => t)}, default: -1)`;
  const pointee = (x: string) => `_Generic((${x}), ${pointerTo()}, default: -1)`;
  const constant = (x: string) => `_Generic((${x}), ${pointerTo(() => 1).split(", ").filter((a) => a.startsWith("const")).join(", ")}, default: 0)`;
  const ptrs = (x: string) => `_Generic((${x}), ${pointerTo((k) => k, 2)}, default: -1)`;
  const call = `fz_probe_fn(${def.params.map((p) => p.name).join(", ")})`;
  const rt = `__typeof__(${call})`;
  const retScalar = `_Generic((${rt} *)0, void *: 0, const void *: 0, ${QUALS.map((q) => arms((t) => `${q}${t} *`)).join(", ")}, default: -1)`;
  const lines = def.params.map(
    (p, i) => `  __asm__ volatile("#FZP param ${i} %c0 %c1 %c2 %c3 %c4" :: "i"(${scalar(p.name)}), "i"(${pointee(p.name)}), "i"(${constant(p.name)}), "i"(${ptrs(p.name)}), "i"(__builtin_classify_type(${p.name})));`,
  );
  return `\n${probeHead(def, name)}{\n  __asm__ volatile("#FZP ret %c0 %c1 %c2" :: "i"(${retScalar}), "i"(${ptrs(`(${rt} *)0`)}), "i"(_Generic((${rt} *)0, ${pointerTo((k) => k, 3)}, default: -1)));\n${lines.join("\n")}\n}\n`;
}

/** For a parameter that points to something else: whether it points to arrays of scalars (`int m[][3]`), as its own probe. */
function rowProbeSource(def: Definition, name: string, p: string): string {
  return `\n${probeHead(def, name)}{\n  __asm__ volatile("#FZP rows %c0 %c1 %c2" :: "i"(_Generic((*${p}), ${pointerTo()}, default: -1)), "i"(_Generic((*${p}), ${pointerTo(() => 1).split(", ").filter((a) => a.startsWith("const")).join(", ")}, default: 0)), "i"(sizeof(*${p}) / sizeof(**${p})));\n}\n`;
}

/** For a parameter that points to something else: whether it points to a complete struct or union, and its size. */
function structProbeSource(def: Definition, name: string, p: string): string {
  return `\n${probeHead(def, name)}{\n  __asm__ volatile("#FZP struct %c0 %c1" :: "i"(__builtin_classify_type(*${p})), "i"(sizeof(*${p})));\n}\n`;
}

/** For a return type that is not a scalar or a pointer to scalars: whether it points to a struct or union. */
function retStructProbeSource(def: Definition, name: string): string {
  const call = `fz_probe_fn(${def.params.map((p) => p.name).join(", ")})`;
  return `\n${probeHead(def, name)}{\n  __asm__ volatile("#FZP retstruct %c0" :: "i"(__builtin_classify_type(*(__typeof__(${call}))0)));\n}\n`;
}

/** The plan, or why the function cannot be fuzzed. `reprobe` compiles a further probe, of a parameter or the return type. */
async function plan(def: Definition, name: string, asm: string, reprobe: (src: string) => Promise<string | undefined>): Promise<Plan | string> {
  const ret = asm.match(/#FZP ret (-?\d+) (-?\d+) (-?\d+)/);
  if (!ret) return "the probe printed nothing";
  const params: Param[] = [];
  for (const [i, p] of def.params.entries()) {
    const m = asm.match(new RegExp(`#FZP param ${i} (-?\\d+) (-?\\d+) (-?\\d+) (-?\\d+) (-?\\d+)`));
    if (!m) return "the probe printed nothing";
    const [scalar, pointee, constant, ptrs, cls] = m.slice(1).map(Number) as [number, number, number, number, number];
    const base = { name: p.name, decl: p.decl, constant: false, buffer: true };
    if (scalar > 0) params.push({ ...base, kind: scalar, buffer: false });
    else if (pointee >= 0) params.push({ ...base, kind: pointee, constant: constant === 1 });
    else if (ptrs >= 0) params.push({ ...base, kind: ptrs, ptrs: true, constant: /\bconst\b[^*]*\*/.test(p.decl) });
    else {
      const r = cls === 5 ? (await reprobe(rowProbeSource(def, name, p.name)))?.match(/#FZP rows (-?\d+) (-?\d+) (\d+)/) : undefined;
      if (r && Number(r[1]) > 0) {
        params.push({ ...base, kind: Number(r[1]), constant: r[2] === "1", rowElems: Number(r[3]) });
        continue;
      }
      // A struct is a buffer of bytes, its rows each one struct: the tests' structs are the seeds.
      const s = cls === 5 ? (await reprobe(structProbeSource(def, name, p.name)))?.match(/#FZP struct (\d+) (\d+)/) : undefined;
      if (s && (s[1] === "12" || s[1] === "13")) {
        params.push({ ...base, kind: 0, rowElems: Number(s[2]) });
        continue;
      }
      const what = cls === 12 || cls === 13 ? "a struct or union passed by value" : cls === 5 ? "a pointer to a function, an incomplete type, arrays of non-scalars or pointers to non-scalars" : "a type the fuzzer does not build";
      return `parameter ${def.kr ? p.name : `\`${p.decl}\``} is ${what}`;
    }
  }
  const [r, rp, rpp] = [Number(ret[1]), Number(ret[2]), Number(ret[3])];
  if (r >= 0) return { params, ret: r, retPtr: 0, kr: def.kr };
  if (rp >= 0) return { params, ret: rp, retPtr: 1, kr: def.kr };
  if (rpp >= 0) return { params, ret: rpp, retPtr: 2, kr: def.kr };
  // A returned pointer to structs is compared as one to bytes.
  const s = (await reprobe(retStructProbeSource(def, name)))?.match(/#FZP retstruct (\d+)/);
  if (s && (s[1] === "12" || s[1] === "13")) return { params, ret: 0, retPtr: 1, kr: def.kr };
  return "the return type is a struct or union, or a pointer to a function, an incomplete type or pointers to non-scalars";
}

// ---- the case's part of the driver ---------------------------------------------------

/** The C type a parameter is passed as: pointers as void *, a K&R float as the double it arrives as. */
function passType(p: Param, kr: boolean): string {
  return p.buffer ? "void *" : kr && p.kind === FLOAT ? "double" : KINDS[p.kind]![1];
}

/** The source's literals: integers, floating-point numbers, and strings and characters of at most 16 bytes. */
export function literals(src: string): { ints: bigint[]; floats: number[]; words: string[] } {
  const words = new Set<string>();
  const unescape = (s: string) =>
    s.replace(/\\(x[0-9a-fA-F]{1,2}|[0-7]{1,3}|.)/g, (_, e: string) =>
      e[0] === "x" ? String.fromCharCode(parseInt(e.slice(1), 16)) : /^[0-7]/.test(e) ? String.fromCharCode(parseInt(e, 8)) : ({ n: "\n", t: "\t", r: "\r", a: "\x07", b: "\b", f: "\f", v: "\v", e: "\x1b" } as Record<string, string>)[e] ?? e,
    );
  for (const m of src.matchAll(/"((?:\\.|[^"\\\n])*)"|'((?:\\.|[^'\\\n])+)'/g)) {
    const w = unescape(m[1] ?? m[2]!);
    if (w.length > 0 && w.length <= 16 && !w.includes("\0") && !/%/.test(w)) words.add(w);
  }
  const code = mask(src);
  const ints = new Set<bigint>();
  for (const m of code.matchAll(/(?<![\w.])(0[xX][0-9a-fA-F]+|0[0-7]*|[1-9][0-9]*)[uUlL]*(?![\w.])/g)) {
    const v = BigInt(/^0[0-7]+$/.test(m[1]!) ? `0o${m[1]!.slice(1)}` : m[1]!);
    if (v < 2n ** 63n) ints.add(v);
  }
  for (const w of words) if (w.length === 1) ints.add(BigInt(w.charCodeAt(0)));
  const floats = new Set<number>();
  for (const m of code.matchAll(/(?<![\w.])((?:\d+\.\d*|\.\d+)(?:[eE][+-]?\d+)?|\d+[eE][+-]?\d+)[fFlL]?(?![\w.])/g)) floats.add(Number(m[1]));
  return { ints: [...ints].slice(0, 64), floats: [...floats].slice(0, 64), words: [...words].slice(0, 64) };
}

const cString = (s: string) => `"${[...new TextEncoder().encode(s)].map((b) => (b >= 0x20 && b < 0x7f && b !== 0x22 && b !== 0x5c && b !== 0x3f ? String.fromCharCode(b) : `\\${b.toString(8).padStart(3, "0")}`)).join("")}"`;

function driverSource(name: string, pl: Plan, lits: ReturnType<typeof literals>): string {
  const n = pl.params.length;
  const retType = pl.retPtr ? "void *" : KINDS[pl.ret]![1];
  const types = n ? pl.params.map((p) => passType(p, pl.kr)).join(", ") : "void";
  const args = pl.params.map((p, k) => (p.buffer ? `a[${k}].p` : pl.kr && p.kind === FLOAT ? `(double)a[${k}].f` : `a[${k}].${KINDS[p.kind]![2]}`)).join(", ");
  const store = pl.retPtr ? "r->p = (void *)" : pl.ret === 0 ? "" : `r->${KINDS[pl.ret]![2]} = `;
  const call = (fn: string) => `${store}${fn}(${args});`;
  const formals = pl.params.map((p, k) => `${passType(p, pl.kr)} p${k}`).join(", ") || "void";
  const record = pl.params.map((p, k) => (p.buffer ? `a[${k}].p = p${k};` : pl.kr && p.kind === FLOAT ? `a[${k}].f = (float)p${k};` : `a[${k}].${KINDS[p.kind]![2]} = p${k};`)).join(" ");
  const forward = `fz_fn_orig(${pl.params.map((_, k) => `p${k}`).join(", ")})`;
  return `#define FZ_NPARAMS ${n}
#define FZ_RET ${KINDS[pl.ret]![0]}
#define FZ_RET_PTR ${pl.retPtr}
#define FZ_NINTS ${lits.ints.length}
#define FZ_NFLOATS ${lits.floats.length}
#define FZ_NWORDS ${lits.words.length}
#include "${DRIVER}"
static const long long fz_ints[FZ_NINTS + 1] = { ${lits.ints.map((v) => `${v}LL, `).join("")}0 };
static const double fz_floats[FZ_NFLOATS + 1] = { ${lits.floats.map((v) => `${v}, `).join("")}0 };
static const char *const fz_words[FZ_NWORDS + 1] = { ${lits.words.map((w) => `${cString(w)}, `).join("")}0 };
static const struct fz_param fz_params[FZ_NPARAMS + 1] = { ${pl.params.map((p) => `{ "${p.name}", ${KINDS[p.kind]![0]}, ${p.buffer ? 1 : 0}, ${p.constant ? 1 : 0}, ${(p.rowElems ?? 0) * FZ_ELEMS}, ${p.ptrs ? 1 : 0} }, `).join("")}{ 0 } };
extern ${retType} fz_fn_orig(${types}) __asm__("fz_orig_${name}");
#ifdef FZ_DIFF
extern ${retType} fz_fn_alt(${types}) __asm__("fz_alt_${name}");
extern ${retType} fz_fn_unlace(${types}) __asm__("${name}");
#endif
static void fz_call(int which, union fz_val *a, union fz_val *r) {
  (void)a, (void)r;
  switch (which) {
  case 0: ${call("fz_fn_orig")} break;
#ifdef FZ_DIFF
  case 1: ${call("fz_fn_alt")} break;
  case 2: ${call("fz_fn_unlace")} break;
#endif
  }
}
#ifdef FZ_REC
${retType} fz_rec_entry(${formals}) __asm__("${name}");
${retType} fz_rec_entry(${formals}) {
  union fz_val a[FZ_NPARAMS + 1];
  memset(a, 0, sizeof a);
  ${record}
  fz_record(a);
  ${pl.ret === 0 && !pl.retPtr ? `${forward};` : `return ${forward};`}
}
#endif
`;
}

// ---- building and running ---------------------------------------------------------------

/** How the dataset's ingest compiled the function (theseus/ingest/exebench.ts, decompile_eval.ts), less -O. */
function originalFlags(c: CorpusCase, compiler: string): string[] {
  const permissive =
    compiler === "clang"
      ? ["-Wno-error=implicit-function-declaration", "-Wno-error=implicit-int", "-Wno-error=int-conversion", "-Wno-error=incompatible-pointer-types", "-Wno-error=incompatible-function-pointer-types", "-Wno-error=return-mismatch"]
      : ["-fpermissive"];
  return [...(c.dataset === "exebench" ? ["-std=gnu11"] : []), "-w", ...permissive, "-ffp-contract=off"];
}

const SANITIZE = ["-fsanitize=address,undefined,float-cast-overflow", "-fno-sanitize-recover=all", "-fno-omit-frame-pointer"];

/** The original's writable sections, renamed so the driver can see whether a call writes them. */
const DATA_SECTIONS = [".data=fz_orig_data", ".bss=fz_orig_bss", ".data.rel=fz_orig_rel", ".data.rel.local=fz_orig_rel"].flatMap((s) => ["--rename-section", s]);

export interface FuzzOptions {
  /** Inputs to generate (default 1000): each is one call of the sanitized original and two or three compared calls. */
  inputs?: number;
  /** Wall-clock seconds for the sanitizer pass and for the comparison (default 5 each). */
  seconds?: number;
  /** Divergent inputs to show in the report (default 1). */
  examples?: number;
}

type Step = { ok: boolean; output: string };

/** Builds the decompiled function's objects in `dir`; for unlace, exec.ts's buildUnit. */
export type UnitBuilder = (dir: string) => Promise<Unit | ExecResult>;

let runs = 0;

/**
 * Fuzz the decompiled function of case `c` against the original. `unit` builds its
 * objects (for unlace: `(dir) => buildUnit(unlace, c, dir, env)`). The work happens in
 * a directory under `scratch`, removed after.
 */
export async function fuzzCase(c: CorpusCase, scratch: string, unit: UnitBuilder, opts: FuzzOptions = {}): Promise<FuzzResult> {
  const t0 = performance.now();
  const skip = (detail: string): FuzzResult => ({ status: "skipped", detail });
  if (!c.exec || !("harness" in c.exec) || !c.function || !c.source || c.language !== "c") return skip("no C source and test harness");
  const test = c.exec;
  const name = c.function;
  const def = findDefinition(c.source, name);
  if (!def) return skip(`no definition of ${name} in the source`);
  if (def.variadic) return skip("a variadic function");
  if (def.params.some((p) => !p.name)) return skip("a parameter without a name");

  const dir = join(scratch, `fuzz-${createHash("sha256").update(c.id).digest("hex").slice(0, 12)}-${process.pid}-${runs++}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  try {
    return await fuzzIn(dir, unit, c, test, c.source, name, def, opts, t0);
  } finally {
    if (!process.env.THESEUS_FUZZ_KEEP) rmSync(dir, { recursive: true, force: true });
  }
}

async function fuzzIn(dir: string, unit: UnitBuilder, c: CorpusCase, test: HarnessTest, src: string, name: string, def: Definition, opts: FuzzOptions, t0: number): Promise<FuzzResult> {
  const skip = (detail: string): FuzzResult => ({ status: "skipped", detail });
  const sh = (cmd: string[], tail = 40): Promise<Step> => run(cmd, { cwd: dir, tail });
  const cc = c.compiler === "clang" ? "clang" : "gcc";
  const other = cc === "clang" ? "gcc" : "clang";
  const opt = c.opt && /^O[0-3s]$/.test(c.opt) ? c.opt : "O2";

  // The original's unit, as the ingest built it: the context, then the source with the
  // function's head made external (exebench.ts drops static and inline the same way).
  const head = def.head.replace(/\b(static|inline|__inline__|__inline|extern)\b/g, " ");
  const source = src.slice(0, def.start) + head + src.slice(def.body);
  const original = `${c.context ?? ""}\n${source}\n`;
  writeFileSync(join(dir, "orig.c"), original);
  writeFileSync(join(dir, "probe.c"), original + probeSource(def, name));
  const probe = await sh([cc, "-S", "-o", "probe.s", ...originalFlags(c, cc), "probe.c"]);
  if (!probe.ok) return skip(`the probe does not build:\n${probe.output}`);
  const reprobe = async (probe: string) => {
    writeFileSync(join(dir, "rows.c"), original + probe);
    const r = await sh([cc, "-S", "-o", "rows.s", ...originalFlags(c, cc), "rows.c"]);
    return r.ok ? readFileSync(join(dir, "rows.s"), "utf8") : undefined;
  };
  const pl = await plan(def, name, readFileSync(join(dir, "probe.s"), "utf8"), reprobe);
  if (typeof pl === "string") return skip(pl);
  writeFileSync(join(dir, "case.c"), driverSource(name, pl, literals(src)));
  writeFileSync(join(dir, "harness.c"), test.harness);

  // Every object, four compilers at a time: the original as the binary has it, a second build
  // of it (the other compiler, another -O), the sanitized build and the decompiled unit; then
  // the test harness and the driver three ways.
  const altOpt = opt === "O0" ? "O2" : "O0";
  mkdirSync(join(dir, "unit"), { recursive: true });
  const decompiled = unit(join(dir, "unit"));
  const waves: Record<string, () => Promise<Step>>[] = [
    {
      orig: () => sh([cc, "-c", `-${opt}`, ...originalFlags(c, cc), "orig.c", "-o", "orig.o"]),
      alt: () => sh([other, "-c", `-${altOpt}`, ...originalFlags(c, other), "orig.c", "-o", "alt.o"]),
      san: () => sh([cc, "-c", "-O1", "-g", ...SANITIZE, ...originalFlags(c, cc), "orig.c", "-o", "san.o"]),
    },
    {
      harness: () => sh(["cc", "-c", "-O0", "-w", "-fno-strict-aliasing", ...(test.cflags ?? []), "harness.c", "-o", "harness.o"]),
      ...Object.fromEntries(["SAN", "DIFF", "REC"].map((m) => [m, () => sh(["cc", "-c", "-O1", "-w", `-DFZ_${m}`, "case.c", "-o", `drv_${m}.o`])])),
    },
  ];
  for (const wave of waves) {
    const done = await Promise.all(Object.entries(wave).map(async ([what, step]) => [what, await step()] as const));
    const failed = done.find(([, r]) => !r.ok);
    if (failed) return skip(`${failed[0]} does not build:\n${failed[1].output}`);
  }
  const u = await decompiled;
  if ("status" in u) return skip(`the decompiled unit does not build (${u.status}):\n${u.detail}`);

  // The driver's own calls into libc must not land in a function of the same name.
  const undef = await sh(["nm", "-u", "drv_SAN.o"], 10_000);
  if (undef.output.split("\n").some((l) => l.trim().split(/\s+/).pop() === name)) return skip(`${name} is a libc function the driver calls`);
  const sym = (o: string, renames: string[]) => sh(["objcopy", ...renames, o]);
  const defined = (await sh(["nm", "-g", "--defined-only", "alt.o"], 10_000)).output.split("\n").map((l) => l.trim().split(/\s+/).pop()!).filter((s) => s && /^\w+$/.test(s));
  const renamed = await Promise.all([
    sym("orig.o", ["--redefine-sym", `${name}=fz_orig_${name}`, ...DATA_SECTIONS]),
    sym("san.o", ["--redefine-sym", `${name}=fz_orig_${name}`]),
    sym("alt.o", defined.flatMap((s) => ["--redefine-sym", `${s}=fz_alt_${s}`])),
  ]);
  const bad = renamed.find((r) => !r.ok);
  if (bad) return skip(`objcopy:\n${bad.output}`);
  const ld = test.ldflags ?? [];
  const links = await Promise.all([
    sh([cc, "-fsanitize=address,undefined", "-o", "fz_san", "drv_SAN.o", "san.o", "-lm", ...ld]),
    sh(["cc", "-o", "fz_diff", "drv_DIFF.o", "orig.o", "alt.o", ...u.objects, "-lm", ...ld]),
    // The test harness defines the source's helpers too (decompile_eval.ts): the original's copies win.
    sh(["cc", "-o", "fz_rec", "orig.o", "drv_REC.o", "harness.o", "-lm", ...ld, "-Wl,-z,muldefs"]),
  ]);
  if (!links[0]!.ok) return skip(`the sanitized original does not link:\n${links[0]!.output}`);
  if (!links[1]!.ok) return skip(`the comparison does not link:\n${links[1]!.output}`);

  // The seeds: the arguments the dataset's own tests pass. A harness that fails to link
  // with the recorder leaves the fuzzer without them.
  if (links[2]!.ok) await run(["timeout", "-s", "KILL", "10", "./fz_rec"], { cwd: dir, env: { FZ_SEEDS: join(dir, "seeds.bin") }, tail: 5 });
  if (!existsSync(join(dir, "seeds.bin"))) writeFileSync(join(dir, "seeds.bin"), "");

  const inputs = opts.inputs ?? 1000;
  const seconds = opts.seconds ?? 5;
  const seed = BigInt(`0x${createHash("sha256").update(c.id).digest("hex").slice(0, 15)}`).toString();
  const san = await sh(["timeout", "-s", "KILL", String(seconds + 30), "./fz_san", "seeds.bin", "inputs.bin", String(inputs), "100", String(seconds), seed], 1000);
  const sanLine = san.output.match(/^FZ generated (\d+) kept (\d+) timeout (\d+) sanitizer (\d+) seeds (\d+)/m);
  if (!sanLine) return skip(`the sanitizer pass failed:\n${san.output.slice(-2000)}`);
  const [generated, , timeout, sanitizer, seeds] = sanLine.slice(1).map(Number) as [number, number, number, number, number];
  const sanitizerKinds: Record<string, number> = {};
  for (const m of san.output.matchAll(/^FZ san (\d+) ([^\t\n]*)/gm)) sanitizerKinds[m[2]!] = Number(m[1]);

  const diff = await run(["timeout", "-s", "KILL", String(seconds + 60), "./fz_diff", "inputs.bin", "1000", String(seconds), String(opts.examples ?? 1)], { cwd: dir, tail: 100_000 });
  const diffLine = diff.output.match(/^FZ inputs (\d+) same (\d+) diverged (\d+) unstable (\d+) orig_timeout (\d+) writes_globals (\d+) nan (\d+)/m);
  if (!diffLine) return skip(`the comparison failed:\n${diff.output.slice(-2000)}`);
  const [compared, same, diverged, unstable, , writesGlobals, nan] = diffLine.slice(1).map(Number) as [number, number, number, number, number, number, number];
  const labels: Record<string, number> = {};
  for (const m of diff.output.matchAll(/^FZ label (\S+) (\d+)$/gm)) labels[m[1]!] = Number(m[2]);
  const examples = [...diff.output.matchAll(/^FZ example (\S+)\n([\s\S]*?)^FZ end$/gm)].map((m) => ({ label: m[1]!, text: m[2]!.trimEnd() }));
  const stats: FuzzStats = { generated, sanitizer, timeout, seeds, compared, same, diverged, nan, unstable, sanitizerKinds, labels, seconds: Math.round((performance.now() - t0) / 100) / 10 };
  const summary = [
    `${generated} inputs generated (${seeds} from the dataset's tests); dropped: ${sanitizer} on which the original trips a sanitizer${sanitizer ? ` (${Object.entries(sanitizerKinds).map(([k, n]) => `${k}: ${n}`).join(", ")})` : ""}, ${timeout} past the time limit.`,
    `${compared} compared: ${same} the same, ${diverged} different, ${unstable} dropped because two builds of the original disagree.`,
  ];
  if (compared === 0) return { status: "skipped", detail: ["no input runs cleanly through the original", ...summary].join("\n"), stats };
  if (writesGlobals > 0) return { status: "skipped", detail: [`the original writes its globals on ${writesGlobals} of ${compared} inputs: an output the fuzzer does not compare`, ...summary].join("\n"), stats };
  if (diverged === 0) return { status: "same", detail: summary.join("\n"), stats };
  return {
    status: "diverges",
    label: examples[0]?.label ?? Object.keys(labels)[0],
    detail: [
      `The decompiled function passes the tests but differs from the original on ${diverged} of ${compared} inputs (${Object.entries(labels).map(([k, n]) => `${k}: ${n}`).join(", ")})${nan ? `; ${nan} of them have a NaN or an infinity among the arguments` : ""}.`,
      "",
      ...examples.map((e) => e.text),
      "",
      ...summary,
    ].join("\n"),
    stats,
  };
}

// One case from the command line: bun theseus/harness/fuzz.ts <case id> <unlace> [examples]
if (import.meta.main) {
  const { caseById } = await import("./corpus.ts");
  const [id, unlace, examples] = process.argv.slice(2);
  const c = id ? caseById(id) : undefined;
  if (!c || !unlace) {
    console.error("usage: bun theseus/harness/fuzz.ts <case id> <unlace binary> [examples]");
    process.exit(2);
  }
  const specs = { UNLACE_SPECS: process.env.UNLACE_SPECS ?? join(import.meta.dir, "..", "..", "specs") };
  const scratch = join(process.env.TMPDIR ?? "/tmp", "theseus-fuzz");
  mkdirSync(scratch, { recursive: true });
  const r = await fuzzCase(c, scratch, (dir) => buildUnit(unlace, c, dir, specs), { examples: Number(examples ?? 3) });
  console.log(`${r.status}${r.label ? ` (${r.label})` : ""}\n${r.detail}`);
  if (r.stats) console.log(JSON.stringify(r.stats));
}
