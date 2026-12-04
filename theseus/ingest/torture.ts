// The compilers' own execution test suites as datasets whose test is the program
// itself: GCC 15.2's c-torture execute tests (`gcc_torture`) and the C programs of
// LLVM's test-suite SingleSource (`llvm_singlesource`).
//
//   bun theseus/ingest/torture.ts <gcc|llvm> [--compilers gcc,clang] [--opts O0,O1,O2,O3] [--tests REGEX] [--jobs N]
//                                 [--no-refs | --refs-only] [--refs ida,ghidra] [--ida-jobs N] [--ghidra-jobs N]
//
// The dataset holds what one run built: with --tests, only those tests (try them with
// THESEUS_DATASETS set to a scratch directory).
//
// Sources (no full clone of gcc or llvm-project), under ~/.cache/theseus/sources:
//   tar -xJf /var/cache/distfiles/gcc-15.2.0.tar.xz --wildcards 'gcc-15.2.0/gcc/testsuite/gcc.c-torture/execute/*'
//   git clone --depth 1 --filter=blob:none --sparse https://github.com/llvm/llvm-test-suite && git sparse-checkout set SingleSource
//
// Every test is a self-checking program: a c-torture test calls abort() on a wrong
// result and exits 0, a SingleSource test prints what its reference output holds.
// Each is built with gcc and clang at each -O level as a position-independent
// executable that keeps semantic interposition (-fPIC -pie; clang also
// -fsemantic-interposition), so every use of a global function goes through its
// symbol and none is inlined or cloned into its callers; the object file is kept.
// Static functions are built global: the source loses `static` on the functions
// the compiler keeps at -O0 (not on static inline ones, which would lose their
// definition), and their cases have the feature was_static.
// A case is one global function other than main: the target links the object, the
// function weakened, with unlace's C for it and runs the program (exec.ts,
// programTest). A function is kept only when the program reaches it through its
// symbol: linked with a stub that aborts in its place, the program must fail; and
// only when the function's own source, built at -O0 and at -O2, passes in its place,
// so the test checks what the function computes and not its code. The program itself
// must pass as built, and again relinked the oracle's way with the functions weak and
// none replaced.
//
// Skipped: tests that need another target or an effective target this machine
// lacks (trampolines and nested functions, decimal float, expensive tests), that
// set their own -O level, that do not build or do not pass as compiled, or that run
// longer than RUN_LIMIT_S; functions the program never reaches through their symbol
// (never called, or inlined), whose source fails in their place (stack layout, return
// addresses, checks that the optimizer removed a call), and functions named like a
// C23 keyword.
// A function whose code is the same at two -O levels is kept once, at the lower one.
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { run } from "theseus";
import { loadDataset, type ProgramTest } from "../harness/corpus.ts";
import { runProgram, sameOutput } from "../harness/exec.ts";
import { type CorpusCase, datasetDir, pool, type RefJob, references, strip, writeManifest } from "./common.ts";

const SOURCES = process.env.THESEUS_SOURCES ?? join(homedir(), ".cache", "theseus", "sources");
const GCC_EXECUTE = join(SOURCES, "gcc-15.2.0", "gcc", "testsuite", "gcc.c-torture", "execute");
const LLVM_SINGLESOURCE = join(SOURCES, "llvm-test-suite", "SingleSource");
/** A program that runs longer than this as built is left out. */
const RUN_LIMIT_S = 20;
/**
 * At most this many cases per program, the same functions at every -O level: a few
 * tests define hundreds of functions with macros (20040705-1, 20040709-*), and
 * would otherwise be a third of the suite.
 */
const MAX_CASES_PER_PROGRAM = 12;
/** The -O levels the function's own source is built at for the control: one of them differs from the case's. */
const CONTROL_LEVELS = ["O0", "O2"];
/** Binaries per Ghidra run: about 5 s each. */
const GHIDRA_BATCH = 500;

type Compiler = "gcc" | "clang";
const OPTS = ["O0", "O1", "O2", "O3"];

/** Every global function goes through its symbol: no inlining or cloning of one into its callers. */
const INTERPOSABLE: Record<Compiler, string[]> = { gcc: ["-fPIC"], clang: ["-fPIC", "-fsemantic-interposition"] };
/** Old C: implicit declarations and loose conversions stay warnings, as the suites assume. */
const PERMISSIVE: Record<Compiler, string[]> = {
  gcc: ["-fpermissive"],
  clang: ["-Wno-error=implicit-function-declaration", "-Wno-error=implicit-int", "-Wno-error=int-conversion", "-Wno-error=incompatible-pointer-types", "-Wno-error=incompatible-function-pointer-types", "-Wno-error=return-mismatch"],
};

interface Test {
  suite: "gcc_torture" | "llvm_singlesource";
  /** The source file. */
  path: string;
  /** Unique within the suite, a file name: "pr12345" or "UnitTests_2003-05-07-VarArgs". */
  name: string;
  /** Directory of the test within the suite, a feature ("unittests", "regression", "benchmarks"). */
  group?: string;
  cflags: Partial<Record<Compiler, string[]>> & { all: string[] };
  ldflags: string[];
  args?: string[];
  stdin?: string;
  /** The reference output (LLVM), its md5 when `hash`. */
  reference?: string;
  hash?: boolean;
  tolerance?: ProgramTest["tolerance"];
  /** Why the test is left out for a compiler or -O level, if it is. */
  skip?: (compiler: Compiler, opt: string) => string | undefined;
}

// ---- GCC: dg directives ------------------------------------------------------------

/** The words of a Tcl list: "quoted strings", {braced groups} (inner text), bare words. */
function tclList(s: string): string[] {
  const out: string[] = [];
  let i = 0;
  while (i < s.length) {
    while (i < s.length && /\s/.test(s[i]!)) i++;
    if (i >= s.length) break;
    if (s[i] === "{") {
      let depth = 1;
      let j = i + 1;
      for (; j < s.length && depth; j++) depth += s[j] === "{" ? 1 : s[j] === "}" ? -1 : 0;
      out.push(s.slice(i + 1, j - 1).trim());
      i = j;
    } else if (s[i] === '"') {
      const j = s.indexOf('"', i + 1);
      out.push(s.slice(i + 1, j < 0 ? s.length : j));
      i = j < 0 ? s.length : j + 1;
    } else {
      const j = s.slice(i).search(/\s/);
      out.push(j < 0 ? s.slice(i) : s.slice(i, i + j));
      i = j < 0 ? s.length : i + j;
    }
  }
  return out;
}

/** Effective targets x86_64 Linux has, for selectors; any other keyword is false. */
const HAVE = new Set(["int32plus", "int32", "longlong64", "double64plus", "stdint_types", "c99_runtime", "mmap", "int128", "indirect_calls", "indirect_jumps", "label_values", "untyped_assembly", "return_address", "lp64", "size20plus", "size32plus", "signal", "fpic", "alias", "weak", "sync_char_short", "sync_int_long", "ptr32plus", "linux", "large_double", "x86"]);
/** Effective targets that are true here but a test cannot run under this oracle: nested functions, decimal float, hours of runtime. */
const UNMET = new Set(["trampolines", "dfp", "dfprt", "run_expensive_tests"]);
const TRIPLE = "x86_64-pc-linux-gnu";

const glob = (pattern: string) => new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*").replace(/\?/g, ".")}$`);

/** A dg target selector ("x86_64-*-* i?86-*-*", "! { ... }", "int128", "*-*-*") on this machine. */
function selects(selector: string): boolean {
  const s = selector.trim();
  if (s.startsWith("!")) return !selects(s.slice(1));
  const words = tclList(s);
  if (words.length === 1 && words[0] !== s) return selects(words[0]!);
  for (const [op, every] of [["||", false], ["&&", true]] as const) {
    if (!words.includes(op)) continue;
    const sides = words.join("\u0000").split(`\u0000${op}\u0000`).map((side) => side.split("\u0000").map((w) => `{${w}}`).join(" "));
    return every ? sides.every(selects) : sides.some(selects);
  }
  return words.some((w) => (/\s/.test(w) ? selects(w) : w.includes("-") ? glob(w).test(TRIPLE) : HAVE.has(w)));
}

/** `{ target X }` at the end of a directive: whether it applies here. */
function targetApplies(words: string[]): boolean {
  const sel = words.find((w) => /^target\s/.test(w));
  return sel ? selects(sel.replace(/^target\s+/, "")) : true;
}

/** Flags clang rejects (the LLVM test-suite's own list for its copy of c-torture). */
const CLANG_REJECTS = new Set(["-fno-early-inlining", "-fno-ira-share-spill-slots", "-ftree-loop-distribution", "-fno-tree-bit-ccp", "-fno-tree-coalesce-vars", "-fmodulo-sched", "-fno-tree-ccp", "-fno-tree-dominator-opts", "-fno-tree-vrp", "-fexpensive-optimizations", "-foptimize-strlen", "-mpc64", "-fno-dce", "-fno-ipa-cp"]);

function gccTest(path: string): Test {
  const text = readFileSync(path, "latin1");
  const flags: string[] = [];
  const skips: ((compiler: Compiler, opt: string) => string | undefined)[] = [];
  let fixed: string | undefined;
  for (const m of text.matchAll(/(?:\/\*|\/\/)\s*\{\s*(dg-[\w-]+)\s+(.*?)\}\s*(?:\*\/|$)/gm)) {
    const [kind, rest] = [m[1]!, m[2]!];
    const words = tclList(rest);
    if (kind === "dg-options" || kind === "dg-additional-options") {
      if (!targetApplies(words.slice(1))) continue;
      const f = tclList(words[0]!);
      if (f.some((x) => /^-O/.test(x))) fixed = `sets its own optimization (${words[0]})`;
      flags.push(...f);
    } else if (kind === "dg-require-effective-target") {
      const t = words[0]!;
      if (UNMET.has(t) || (!HAVE.has(t) && !t.includes("-"))) fixed = `needs effective target ${t}`;
    } else if (kind === "dg-do") {
      if (words[0] !== "run") fixed = `dg-do ${words[0]}`;
      else if (!targetApplies(words.slice(1))) fixed = `runs only on ${words.slice(1).join(" ")}`;
    } else if (kind === "dg-skip-if" || kind === "dg-xfail-run-if") {
      const [, sel = "*-*-*", include = "*", exclude = ""] = words;
      if (!selects(sel)) continue;
      const inc = tclList(include);
      const exc = tclList(exclude);
      skips.push((_compiler, opt) => {
        const on = [`-${opt}`, ...flags];
        const hit = inc.includes("*") || inc.some((o) => on.includes(o));
        return hit && !exc.some((o) => on.includes(o)) ? `${kind} ${words[0] ?? ""}`.trim() : undefined;
      });
    }
  }
  const name = path.split("/").pop()!.replace(/\.c$/, "");
  return {
    suite: "gcc_torture",
    path,
    name,
    // gcc-dg-runtest's default flags for this directory.
    cflags: { all: ["-w"], gcc: [...flags], clang: flags.filter((f) => !CLANG_REJECTS.has(f)) },
    ldflags: ["-lm"],
    skip: (compiler, opt) => fixed ?? skips.map((s) => s(compiler, opt)).find(Boolean),
  };
}

// ---- LLVM: the directories' CMakeLists, by hand ----------------------------------------

interface LlvmDir {
  dir: string;
  cflags?: string[];
  ldflags?: string[];
  args?: string[];
  tolerance?: ProgramTest["tolerance"];
  hash?: boolean;
  /** Built with SMALL_PROBLEM_SIZE: -DSMALL_DATASET and the `.small` reference outputs. */
  small?: boolean;
  /** The CMakeLists' Source list, when it names one. */
  sources?: string[];
}

const POLYBENCH = ["datamining/correlation", "datamining/covariance", "linear-algebra/blas/gemm", "linear-algebra/blas/gemver", "linear-algebra/blas/gesummv", "linear-algebra/blas/symm", "linear-algebra/blas/syr2k", "linear-algebra/blas/syrk", "linear-algebra/blas/trmm", "linear-algebra/kernels/2mm", "linear-algebra/kernels/3mm", "linear-algebra/kernels/atax", "linear-algebra/kernels/bicg", "linear-algebra/kernels/doitgen", "linear-algebra/kernels/mvt", "linear-algebra/solvers/cholesky", "linear-algebra/solvers/durbin", "linear-algebra/solvers/gramschmidt", "linear-algebra/solvers/lu", "linear-algebra/solvers/ludcmp", "linear-algebra/solvers/trisolv", "medley/deriche", "medley/floyd-warshall", "medley/nussinov", "stencils/adi", "stencils/fdtd-2d", "stencils/heat-3d", "stencils/jacobi-1d", "stencils/jacobi-2d", "stencils/seidel-2d"];

/** The C directories x86_64 Linux builds, as their CMakeLists configure them (C++, Objective-C and other targets' directories left out; Regression/C/gcc-c-torture is GCC's suite again). */
const LLVM_DIRS: LlvmDir[] = [
  { dir: "UnitTests", cflags: ["-Wno-implicit-function-declaration", "-Wno-implicit-int"] },
  { dir: "UnitTests/Float" },
  { dir: "UnitTests/SignlessTypes", args: ["31415926"] },
  { dir: "UnitTests/SignlessTypes/Large", args: ["31415926"], hash: true },
  { dir: "UnitTests/Threads", cflags: ["-pthread"], ldflags: ["-pthread"] },
  { dir: "UnitTests/Vector" },
  { dir: "UnitTests/Vector/SSE", cflags: ["-msse2", "-ffp-contract=off", "-DFMA_DISABLED=1"], ldflags: ["-lm"], tolerance: { relative: 0.016 } },
  { dir: "UnitTests/HashRecognize" },
  { dir: "Regression/C", cflags: ["-Wno-implicit-int"], ldflags: ["-lm"] },
  { dir: "Benchmarks/BenchmarkGame", ldflags: ["-lm"] },
  { dir: "Benchmarks/BenchmarkGame/Large", ldflags: ["-lm"], hash: true },
  { dir: "Benchmarks/CoyoteBench", ldflags: ["-lm"] },
  { dir: "Benchmarks/Dhrystone", cflags: ["-Wno-implicit-int"], ldflags: ["-lm"] },
  { dir: "Benchmarks/Linpack", cflags: ["-ffp-contract=off", "-DFMA_DISABLED=1"], ldflags: ["-lm"], tolerance: { relative: 0.0001 } },
  { dir: "Benchmarks/McGill", sources: ["chomp.c", "misr.c", "queens.c", "exptree.c"], ldflags: ["-lm"], tolerance: { relative: 0.001 } },
  {
    dir: "Benchmarks/Misc",
    sources: ["ReedSolomon.c", "evalloop.c", "fbench.c", "ffbench.c", "flops-1.c", "flops-2.c", "flops-3.c", "flops-4.c", "flops-5.c", "flops-6.c", "flops-7.c", "flops-8.c", "flops.c", "fp-convert.c", "himenobmtxpa.c", "lowercase.c", "mandel-2.c", "mandel.c", "matmul_f64_4x4.c", "oourafft.c", "perlin.c", "pi.c", "revertBits.c", "richards_benchmark.c", "salsa20.c", "whetstone.c", "dt.c"],
    cflags: ["-Wno-implicit-int"],
    ldflags: ["-lm"],
    tolerance: { relative: 0.001 },
  },
  ...POLYBENCH.map((d) => ({
    dir: `Benchmarks/Polybench/${d}`,
    cflags: ["-I", join(LLVM_SINGLESOURCE, "Benchmarks/Polybench/utilities"), "-DPOLYBENCH_DUMP_ARRAYS", "-DSMALL_DATASET", "-ffp-contract=off", "-DFMA_DISABLED=1", "-DFP_ABSTOLERANCE=1e-5"],
    ldflags: ["-lm"],
    hash: true,
    small: true,
  })),
  { dir: "Benchmarks/Shootout", sources: ["ackermann.c", "ary3.c", "fib2.c", "hash.c", "heapsort.c", "lists.c", "matrix.c", "methcall.c", "nestedloop.c", "objinst.c", "random.c", "sieve.c", "strcat.c", "hello.c"], ldflags: ["-lm"] },
  { dir: "Benchmarks/Stanford", sources: ["Bubblesort.c", "FloatMM.c", "Oscar.c", "Perm.c", "Puzzle.c", "Queens.c", "Quicksort.c", "RealMM.c", "Towers.c", "Treesort.c", "IntMM.c"], ldflags: ["-lm"], tolerance: { relative: 0.001 } },
];

function llvmTests(): Test[] {
  const out: Test[] = [];
  for (const d of LLVM_DIRS) {
    const dir = join(LLVM_SINGLESOURCE, d.dir);
    const files = d.sources ?? readdirSync(dir).filter((f) => f.endsWith(".c")).sort();
    for (const f of files) {
      const base = f.replace(/\.c$/, "");
      const ref = (d.small ? [`${base}.reference_output.small`] : [`${base}.reference_output.little-endian`, `${base}.reference_output`]).map((r) => join(dir, r)).find(existsSync);
      if (!ref) continue;
      const input = join(dir, `${base}.reference_input`);
      out.push({
        suite: "llvm_singlesource",
        path: join(dir, f),
        name: `${d.dir.replaceAll("/", "_")}_${base}`,
        group: d.dir.split("/")[0]!.toLowerCase(),
        // clang's default C standard, which the suite is written for.
        cflags: { all: ["-std=gnu17", "-w", "-I", dir, ...(d.cflags ?? [])] },
        ldflags: d.ldflags ?? [],
        args: d.args,
        stdin: existsSync(input) ? input : undefined,
        reference: ref,
        hash: d.hash,
        tolerance: d.tolerance,
      });
    }
  }
  return out;
}

// ---- C structure ----------------------------------------------------------------------

/** `src` with comments, the contents of string and character literals, and preprocessor lines blanked, offsets kept. */
function mask(src: string): string {
  const out = src.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (out[k] !== "\n") out[k] = " ";
  };
  let lineStart = true;
  for (let i = 0; i < src.length; ) {
    const c = src[i]!;
    if (lineStart && c === "#") {
      let j = i;
      while (j < src.length && src[j] !== "\n") j += src[j] === "\\" && src[j + 1] === "\n" ? 2 : 1;
      blank(i, j);
      i = j;
      continue;
    }
    if (c === "\n") lineStart = true;
    else if (c !== " " && c !== "\t") lineStart = false;
    if (src.startsWith("/*", i)) {
      const j = src.indexOf("*/", i + 2);
      const end = j < 0 ? src.length : j + 2;
      blank(i, end);
      i = end;
    } else if (src.startsWith("//", i)) {
      const j = src.indexOf("\n", i);
      const end = j < 0 ? src.length : j;
      blank(i, end);
      i = end;
    } else if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < src.length && src[j] !== c && src[j] !== "\n") j += src[j] === "\\" ? 2 : 1;
      blank(i + 1, Math.min(j, src.length));
      i = j + 1;
    } else i++;
  }
  return out.join("");
}

interface Definition {
  start: number;
  end: number;
  /** The text before the body: return type, declarator, attributes, K&R parameter declarations. */
  head: string;
}

/** The brace depth at each offset of masked source. */
function braceDepth(m: string): Int32Array {
  const depth = new Int32Array(m.length + 1);
  for (let i = 0, d = 0; i < m.length; i++) {
    depth[i] = d;
    if (m[i] === "{") d++;
    else if (m[i] === "}") d = Math.max(0, d - 1);
  }
  return depth;
}

/** The file-scope definition of function `name`, modern or K&R. */
function definition(src: string, m: string, name: string): Definition | undefined {
  const depth = braceDepth(m);
  for (const hit of m.matchAll(new RegExp(`\\b${name}\\s*\\(`, "g"))) {
    if (depth[hit.index] !== 0) continue;
    let k = hit.index + hit[0].length;
    for (let p = 1; k < m.length && p; k++) p += m[k] === "(" ? 1 : m[k] === ")" ? -1 : 0;
    const open = m.indexOf("{", k);
    if (open < 0) continue;
    const between = m.slice(k, open);
    const params = m.slice(hit.index + hit[0].length, k - 1);
    // Modern: nothing but attributes before the body. K&R: identifiers in the list, declarations before the body.
    const modern = !/[;=,]/.test(between.replace(/__attribute__\s*\(\(.*?\)\)/gs, ""));
    const knr = /^\s*[A-Za-z_]\w*(\s*,\s*[A-Za-z_]\w*)*\s*$/.test(params) && /;\s*$/.test(between) && !/=/.test(between);
    if (!modern && !knr) continue;
    let end = open;
    for (let p = 0; end < m.length; end++) {
      if (m[end] === "{") p++;
      else if (m[end] === "}" && --p === 0) break;
    }
    let start = hit.index;
    while (start > 0 && !/[;}]/.test(m[start - 1]!)) start--;
    while (/\s/.test(src[start] ?? "")) start++;
    return { start, end: end + 1, head: src.slice(start, open) };
  }
  return undefined;
}

/** Whether a file-scope declaration of `name` says inline (`inline`, `__inline`, `__inline__`). */
const declaredInline = (m: string, name: string) => new RegExp(`(?<!\\w)(?:__)?inline(?:__)?(?!\\w)[^;{}]*\\b${name}\\s*\\(`).test(m);
/** C23's keywords: gcc 15 builds unlace's C as C23, where a function cannot have these names. */
const C23_KEYWORDS = new Set(["bool", "true", "false", "nullptr", "static_assert", "thread_local", "alignas", "alignof", "constexpr", "typeof", "typeof_unqual"]);

/**
 * `src` with `static` dropped from the file-scope declarations of the functions
 * `names`, offsets kept: they get a global symbol, so the program calls them
 * through it like its other functions.
 */
function destatic(src: string, m: string, names: Set<string>): string {
  // Attributes blanked, so their parentheses do not end a declaration.
  const plain = m.replace(/__attribute__\s*\(\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)\)/g, (s) => " ".repeat(s.length));
  const depth = braceDepth(plain);
  const out = src.split("");
  for (const hit of plain.matchAll(/\bstatic\b[^;{}()=]*?\b([A-Za-z_]\w*)\s*\(/g)) {
    if (depth[hit.index] === 0 && names.has(hit[1]!)) out.splice(hit.index, 6, ..."      ");
  }
  return out.join("");
}

/**
 * `src` with `static` dropped from its file-scope variables, offsets kept: the
 * control's copy of a function then reaches the program's own variables through
 * their names (a static's references go through its section, out of reach).
 */
function destaticData(src: string, m: string): string {
  const plain = m.replace(/__attribute__\s*\(\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)\)/g, (s) => " ".repeat(s.length));
  const depth = braceDepth(plain);
  const out = src.split("");
  for (const hit of plain.matchAll(/\bstatic\b/g)) {
    if (depth[hit.index] !== 0) continue;
    // Up to the initializer or the end, past a struct's members: a parenthesis first is a function's.
    let k = hit.index;
    for (let nest = 0; k < plain.length; k++) {
      if (plain[k] === "{") nest++;
      else if (plain[k] === "}") nest--;
      else if (nest === 0 && /[=;(]/.test(plain[k]!)) break;
    }
    if (plain[k] !== "(") out.splice(hit.index, 6, ..."      ");
  }
  return out.join("");
}

// ---- building ---------------------------------------------------------------------------

interface Job {
  test: Test;
  compiler: Compiler;
  opt: string;
  /** The binary's file name, unique in the dataset. */
  name: string;
}

/** Each case with its code's key, for keeping one of several -O levels that compiled a function alike. */
type Built = { cases: { c: CorpusCase; code: string }[]; dropped: Map<string, string[]>; skip?: undefined } | { skip: string; detail?: string };

const firstLines = (s: string, n = 4) => s.split("\n").slice(0, n).join("\n");

/** The program's output as the oracle records it: stdout and stderr, then "exit <status>". */
async function runOriginal(exe: string, test: Test, work: string): Promise<{ output: string; seconds: number }> {
  const out = join(work, "original.out");
  const t0 = Date.now();
  await run(["sh", "-c", 'ulimit -c 0; out=$1; in=$2; shift 2; "$@" > "$out" 2>&1 < "$in"; echo "exit $?" >> "$out"', "sh", out, test.stdin ?? "/dev/null", "timeout", "-s", "KILL", String(RUN_LIMIT_S), exe, ...(test.args ?? [])], { cwd: work });
  return { output: existsSync(out) ? readFileSync(out, "latin1") : "", seconds: (Date.now() - t0) / 1000 };
}

/** The original passes: c-torture exits 0, SingleSource prints its reference output. */
function originalPasses(test: Test, output: string): boolean {
  if (!test.reference) return /(^|\n)exit 0\n$/.test(output);
  const ref = readFileSync(test.reference, "latin1");
  if (test.hash) return createHash("md5").update(Buffer.from(output, "latin1")).digest("hex") === ref.trim();
  return sameOutput(output, ref, test.tolerance ?? {});
}

/** The object's functions of a binding: name -> size. */
async function functions(object: string, binding: "GLOBAL" | "LOCAL"): Promise<Map<string, number>> {
  const r = await run(["readelf", "-sW", object], { cwd: "/tmp", tail: 100_000 });
  const out = new Map<string, number>();
  for (const l of r.output.split("\n")) {
    const m = l.match(/^\s*\d+:\s+[0-9a-f]+\s+(0x[0-9a-f]+|\d+)\s+FUNC\s+(\w+)\s+\w+\s+\d+\s+(\S+)$/);
    if (m && (m[2] === binding || (binding === "GLOBAL" && m[2] === "WEAK"))) out.set(m[3]!, Number(m[1]));
  }
  return out;
}

/** The global symbols an object defines. */
async function definedGlobals(object: string): Promise<Set<string>> {
  const r = await run(["readelf", "-sW", object], { cwd: "/tmp", tail: 100_000 });
  const out = new Set<string>();
  for (const l of r.output.split("\n")) {
    const m = l.match(/^\s*\d+:\s+[0-9a-f]+\s+(?:0x[0-9a-f]+|\d+)\s+\w+\s+(GLOBAL|WEAK)\s+\w+\s+(\w+)\s+(\S+)$/);
    if (m && m[2] !== "UND") out.add(m[3]!);
  }
  return out;
}

/** The function's code in the object, addresses left out: equal for the same code at two -O levels. */
async function codeKey(object: string, fn: string): Promise<string> {
  const r = await run(["objdump", "-dr", "--no-show-raw-insn", `--disassemble=${fn}`, object], { cwd: "/tmp", tail: 1_000_000 });
  const body = r.output
    .split("\n")
    .filter((l) => /^\s+[0-9a-f]+:/.test(l))
    .map((l) => l.replace(/^\s+[0-9a-f]+:\s*/, "").replace(/\b[0-9a-f]+ </g, "<"))
    .join("\n");
  return createHash("sha256").update(body).digest("hex");
}

interface Calls {
  libc: boolean;
  local: boolean;
}

async function callsOf(exe: string, fn: string): Promise<Calls> {
  const r = await run(["objdump", "-d", "--no-show-raw-insn", `--disassemble=${fn}`, exe], { cwd: "/tmp", tail: 100_000 });
  const calls = { libc: false, local: false };
  for (const line of r.output.split("\n")) {
    const target = line.match(/\t(?:call|jmp)\S*\s.*<([^>]+)>\s*$/)?.[1];
    if (!target || target.startsWith(`${fn}+`) || target === fn) continue;
    if (target.includes("@")) calls.libc = true;
    else calls.local = true;
  }
  return calls;
}

function features(job: Job, body: string, fn: string, size: number, calls: Calls): Record<string, boolean> {
  const b = mask(body);
  const f: Record<string, boolean> = {
    [`dataset_${job.test.suite}`]: true,
    [`from_${job.test.suite}`]: true,
    ...(job.test.group ? { [`llvm_${job.test.group}`]: true } : {}),
    lang_c: true,
    [`compiler_${job.compiler}`]: true,
    [`opt_${job.opt}`]: true,
    has_loop: /\b(for|while)\s*\(|\bdo\s*\{/.test(b),
    has_switch: /\bswitch\s*\(/.test(b),
    has_recursion: (b.match(new RegExp(`\\b${fn}\\s*\\(`, "g")) ?? []).length > 1,
    has_goto: /\bgoto\b/.test(b),
    uses_float: /\b(float|double)\b/.test(b),
    uses_long_double: /\blong\s+double\b/.test(b),
    uses_complex: /\b_Complex\b|__complex__/.test(b),
    uses_int128: /__int128/.test(b),
    uses_vector: /vector_size|__m128|__m256|\b_mm_/.test(b),
    uses_bitfield: /:\s*\d+\s*[;,]/.test(b) && /\b(struct|union)\b/.test(b),
    uses_varargs: /\.\.\.|\bva_(arg|start|list)\b/.test(b),
    uses_builtin: /__builtin_/.test(b),
    uses_setjmp: /\b(setjmp|longjmp)\b/.test(b),
    calls_libc: calls.libc,
    calls_local: calls.local,
    [size < 128 ? "size_small" : size < 512 ? "size_medium" : "size_large"]: true,
    has_exec: true,
  };
  return Object.fromEntries(Object.entries(f).filter(([, v]) => v));
}

async function build(job: Job): Promise<Built> {
  const { test, compiler, opt } = job;
  const why = test.skip?.(compiler, opt);
  if (why) return { skip: why };
  const ds = datasetDir(test.suite);
  const work = mkdtempSync(join(tmpdir(), "theseus-torture-"));
  try {
    const object = join(work, "t.o");
    const exe = join(work, "t");
    // The work directory's random name kept out of the program (__FILE__ in an assert), so a rebuild is byte for byte the same.
    const flags = [`-${opt}`, ...INTERPOSABLE[compiler], ...PERMISSIVE[compiler], `-ffile-prefix-map=${work}=.`, "-iquote", dirname(test.path), ...test.cflags.all, ...(test.cflags[compiler] ?? [])];
    // The static functions the compiler keeps at -O0 lose `static`, so they are called through their symbols too.
    const probe = await run([compiler, ...flags, "-O0", "-c", test.path, "-o", object], { cwd: work, tail: 20 });
    if (!probe.ok) return { skip: "compile", detail: firstLines(probe.output) };
    const original = readFileSync(test.path, "latin1");
    const statics = new Set([...(await functions(object, "LOCAL")).keys()].filter((n) => !n.includes(".") && !declaredInline(mask(original), n)));
    const src = statics.size ? destatic(original, mask(original), statics) : original;
    const source = join(work, basename(test.path));
    writeFileSync(source, src, "latin1");
    const unless = statics.size ? "_without_static" : "";
    const cc = await run([compiler, ...flags, "-c", source, "-o", object], { cwd: work, tail: 20 });
    if (!cc.ok) return { skip: `compile${unless}`, detail: firstLines(cc.output) };
    const ldflags = ["-pie", ...new Set([...test.ldflags, "-lm"])];
    const ld = await run([compiler, ...flags, object, "-o", exe, ...ldflags], { cwd: work, tail: 20 });
    if (!ld.ok) return { skip: `link${unless}`, detail: firstLines(ld.output) };
    const ran = await runOriginal(exe, test, work);
    if (ran.seconds > RUN_LIMIT_S * 0.9) return { skip: "too_slow" };
    if (!originalPasses(test, ran.output)) return { skip: `fails_as_built${unless}`, detail: ran.output.slice(-300) };

    const masked = mask(src);
    const dropped = new Map<string, string[]>();
    const drop = (k: string, fn: string) => dropped.set(k, [...(dropped.get(k) ?? []), `${job.name}:${fn}`]);
    const candidates: { fn: string; size: number }[] = [];
    for (const [fn, size] of await functions(object, "GLOBAL")) {
      if (fn === "main") continue;
      if (C23_KEYWORDS.has(fn)) drop("named_like_a_c23_keyword", fn);
      else candidates.push({ fn, size });
    }
    if (!candidates.length) return { skip: "no_global_function" };
    // The same functions at every -O level, whatever order the compiler emitted them in.
    const order = (fn: string) => createHash("sha256").update(fn).digest("hex");
    candidates.sort((a, b) => (order(a.fn) < order(b.fn) ? -1 : 1));

    // A function a macro writes has its definition in the preprocessed source only.
    let expanded: { src: string; masked: string } | undefined;
    const sourceOf = async (fn: string): Promise<{ body: string; context: string } | undefined> => {
      const def = definition(src, masked, fn);
      if (def) return { body: src.slice(def.start, def.end), context: `${src.slice(0, def.start).trim()}\n\n/* ... */\n\n${src.slice(def.end).trim()}` };
      if (!expanded) {
        const pre = await run([compiler, ...flags, "-E", "-P", source, "-o", join(work, "pre.i")], { cwd: work, tail: 20 });
        const text = pre.ok ? readFileSync(join(work, "pre.i"), "latin1") : "";
        expanded = { src: text, masked: mask(text) };
      }
      const d = definition(expanded.src, expanded.masked, fn);
      return d ? { body: expanded.src.slice(d.start, d.end), context: src } : undefined;
    };

    const files = {
      binary: join(ds, "bin", job.name),
      unstripped: join(ds, "unstripped", job.name),
      object: join(ds, "obj", `${job.name}.o`),
      expected: join(ds, "expected", `${job.name}.out`),
    };
    for (const f of Object.values(files)) mkdirSync(join(f, ".."), { recursive: true });
    writeFileSync(join(work, "expected"), ran.output, "latin1");
    if (!(await strip(exe, join(work, "stripped")))) return { skip: "strip" };
    // In place by rename, so a reader of the dataset (a run, a Ghidra import) never sees half a file;
    // a program built anew drops its references.
    if (place(join(work, "stripped"), files.binary)) for (const tool of ["ida", "ghidra", "angr", "retdec"]) rmSync(join(ds, "refs", `${job.name}.${tool}.json`), { force: true });
    place(object, files.object);
    place(exe, files.unstripped);
    place(join(work, "expected"), files.expected);
    const symbols = new Map((await run(["nm", "--defined-only", exe], { cwd: work, tail: 100_000 })).output.split("\n").flatMap((l) => {
      const m = l.match(/^([0-9a-f]+)\s+[TW]\s+(\S+)$/);
      return m ? [[m[2]!, `0x${m[1]!.replace(/^0+(?=.)/, "")}`] as const] : [];
    }));
    const timeout_ms = Math.max(10_000, Math.ceil(ran.seconds * 10_000));
    const exec: ProgramTest = { object: files.object, expected: files.expected, ldflags, timeout_ms, ...(test.args ? { args: test.args } : {}), ...(test.stdin ? { stdin: test.stdin } : {}), ...(test.tolerance ? { tolerance: test.tolerance } : {}) };
    const asCase = (fn: string) => ({ id: `${test.suite}/${job.name}/${fn}`, dataset: test.suite, binary: files.binary, address: symbols.get(fn) ?? "", function: fn, unstripped: files.unstripped, language: "c" as const, exec, features: {} });

    // The oracle's own link, every candidate weak and none replaced, reproduces the original.
    const others = candidates.slice(1).flatMap((c) => [`--weaken-symbol=${c.fn}`]);
    const weak = await runProgram(asCase(candidates[0]!.fn), join(work, "weak"), [], others);
    if (weak.status !== "pass") return { skip: "relink_fails", detail: weak.detail };

    // The source built at another -O level, its file-scope statics global, and every
    // global but `fn` weak: the program's own definitions win, its statics made global
    // for it, and only `fn` comes from the source.
    const control = join(work, `control-${basename(test.path)}`);
    writeFileSync(control, destaticData(src, masked), "latin1");
    const controlBuilds = new Map<string, Promise<{ object: string; globals: string[] } | undefined>>();
    const controlObject = async (level: string, fn: string) => {
      let built = controlBuilds.get(level);
      if (!built) {
        built = (async () => {
          const o = join(work, `control-${level}.o`);
          const r = await run([compiler, `-${level}`, ...flags.slice(1), "-c", control, "-o", o], { cwd: work, tail: 20 });
          return r.ok ? { object: o, globals: [...(await definedGlobals(o))] } : undefined;
        })();
        controlBuilds.set(level, built);
      }
      const all = await built;
      if (!all) return undefined;
      const out = join(work, `control-${level}-${fn}.o`);
      const others = all.globals.filter((s) => s !== fn);
      // Its constructors would run a second time.
      const ctors = [".init_array", ".fini_array", ".ctors", ".dtors"].flatMap((s) => [`--remove-section=${s}`, `--remove-section=.rela${s}`]);
      await run(["objcopy", ...others.map((s) => `--weaken-symbol=${s}`), ...ctors, all.object, out], { cwd: work, tail: 20 });
      return { object: out, globalize: others.map((s) => `--globalize-symbol=${s}`) };
    };
    const cases: { c: CorpusCase; code: string }[] = [];
    for (const { fn, size } of candidates) {
      if (cases.length === MAX_CASES_PER_PROGRAM) {
        drop("over_the_cap_per_program", fn);
        continue;
      }
      if (!symbols.has(fn)) {
        drop("no_symbol", fn);
        continue;
      }
      // A stub that aborts in the function's place must make the program fail.
      const stubDir = join(work, `stub-${fn}`);
      mkdirSync(stubDir, { recursive: true });
      writeFileSync(join(stubDir, "stub.c"), `void ${fn}(void) { __builtin_abort(); }\n`);
      const sc = await run(["cc", "-c", "-fPIC", "-w", join(stubDir, "stub.c"), "-o", join(stubDir, "stub.o")], { cwd: stubDir, tail: 20 });
      if (!sc.ok) {
        drop("stub_build", fn);
        continue;
      }
      const stubbed = await runProgram(asCase(fn), stubDir, [join(stubDir, "stub.o")]);
      if (stubbed.status !== "fail") {
        drop(stubbed.status === "pass" ? "not_reached_through_symbol" : `stub_${stubbed.status}`, fn);
        continue;
      }
      // The function's own source, built at other -O levels, must pass in its place: the
      // test then checks what the function computes, not its code (a stack frame's size
      // or alignment, a return address, behavior the optimizer chose).
      let failsAt: string | undefined;
      for (const level of CONTROL_LEVELS) {
        const o = await controlObject(level, fn);
        const r = o ? await runProgram(asCase(fn), join(work, `control-${level}-${fn}`), [o.object], o.globalize) : undefined;
        if (r?.status !== "pass") {
          failsAt = r ? `source_fails_in_place_at_${level}` : `source_without_static_does_not_build_at_${level}`;
          break;
        }
      }
      if (failsAt) {
        drop(failsAt, fn);
        continue;
      }
      const found = await sourceOf(fn);
      if (!found) {
        drop("no_definition_found", fn);
        continue;
      }
      const { body, context } = found;
      const calls = await callsOf(exe, fn);
      const f = { ...features(job, body, fn, size, calls), ...(statics.has(fn) ? { was_static: true } : {}) };
      const c: CorpusCase = { ...asCase(fn), compiler, opt, size, source: body, context, features: f };
      cases.push({ c, code: await codeKey(object, fn) });
    }
    return { cases, dropped };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

/** `from` moved to `to` unless `to` holds the same bytes; whether it did. */
function place(from: string, to: string): boolean {
  if (existsSync(to) && readFileSync(to).equals(readFileSync(from))) return false;
  const tmp = `${to}.${process.pid}.tmp`;
  copyFileSync(from, tmp);
  renameSync(tmp, to);
  return true;
}

/** The references on disk for each case. */
function attachReferences(cases: CorpusCase[]) {
  const json = (binary: string, tool: string) => join(dir, "refs", `${basename(binary)}.${tool}.json`);
  for (const c of cases) {
    const [ida, ghidra] = [json(c.binary, "ida"), json(c.binary, "ghidra")];
    c.refs = { ...(existsSync(ida) ? { ida } : {}), ...(existsSync(ghidra) ? { ghidra } : {}) };
  }
}

// ---- main ---------------------------------------------------------------------------------

function flag(name: string): string | undefined {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

const suite = process.argv[2];
if (suite !== "gcc" && suite !== "llvm") {
  console.error("usage: bun theseus/ingest/torture.ts <gcc|llvm> [--compilers gcc,clang] [--opts O0,O1,O2,O3] [--tests REGEX] [--jobs N] [--no-refs | --refs-only] [--refs ida,ghidra] [--ida-jobs N] [--ghidra-jobs N]");
  process.exit(2);
}
const dataset = suite === "gcc" ? "gcc_torture" : "llvm_singlesource";
const dir = datasetDir(dataset);
const cases = process.argv.includes("--refs-only") ? loadDataset(dataset) : await buildAll();
if (!process.argv.includes("--no-refs")) await addReferences();

async function buildAll(): Promise<CorpusCase[]> {
  const compilers = (flag("--compilers") ?? "gcc,clang").split(",") as Compiler[];
  const opts = (flag("--opts") ?? OPTS.join(",")).split(",");
  const only = flag("--tests") ? new RegExp(flag("--tests")!) : undefined;
  let tests = suite === "gcc" ? readdirSync(GCC_EXECUTE).filter((f) => f.endsWith(".c")).sort().map((f) => gccTest(join(GCC_EXECUTE, f))) : llvmTests();
  if (only) tests = tests.filter((t) => only.test(t.name));
  const jobs: Job[] = tests.flatMap((test) => compilers.flatMap((compiler) => opts.map((opt) => ({ test, compiler, opt, name: `${test.name}-${compiler}-${opt}` }))));

  const t0 = Date.now();
  let done = 0;
  const results = await pool(jobs, Number(flag("--jobs") ?? 6), async (job) => {
    const r = await build(job);
    if (++done % 200 === 0) console.log(`${done}/${jobs.length} built (${((Date.now() - t0) / 1000).toFixed(0)} s)`);
    return r;
  });
  console.log(`built ${jobs.length} programs of ${tests.length} tests in ${((Date.now() - t0) / 1000).toFixed(0)} s`);

  // One case per function and code: the lowest -O level of the ones that compiled it alike.
  const seen = new Set<string>();
  const cases: CorpusCase[] = [];
  let duplicates = 0;
  const skips = new Map<string, Job[]>();
  const dropped = new Map<string, string[]>();
  results.forEach((r, i) => {
    const job = jobs[i]!;
    if (r.skip !== undefined) {
      const key = `${r.skip} ${job.compiler}`;
      skips.set(key, [...(skips.get(key) ?? []), job]);
      if ((skips.get(key)?.length ?? 0) <= 2 && r.detail) console.log(`skip ${job.name}: ${r.skip}\n  ${r.detail.replaceAll("\n", "\n  ")}`);
      return;
    }
    for (const [k, fns] of r.dropped) dropped.set(k, [...(dropped.get(k) ?? []), ...fns]);
    for (const { c, code } of r.cases) {
      const key = `${job.test.name}\0${job.compiler}\0${c.function}\0${code}`;
      if (seen.has(key)) {
        duplicates++;
        continue;
      }
      seen.add(key);
      cases.push(c);
    }
  });
  // Only the cases' programs stay.
  const kept = new Set(cases.map((c) => c.binary.split("/").pop()!));
  for (const [sub, ext] of [["bin", ""], ["unstripped", ""], ["obj", ".o"], ["expected", ".out"], ["refs", ".ida.json"], ["refs", ".ghidra.json"], ["refs", ".addrs"]] as const) {
    if (!existsSync(join(dir, sub))) continue;
    for (const f of readdirSync(join(dir, sub))) if (f.endsWith(ext) && !kept.has(f.slice(0, f.length - ext.length))) rmSync(join(dir, sub, f), { force: true });
  }
  attachReferences(cases);

  const count = new Map<string, number>();
  for (const c of cases) count.set(`${c.compiler} ${c.opt}`, (count.get(`${c.compiler} ${c.opt}`) ?? 0) + 1);
  const testsWithCases = new Set(cases.map((c) => c.id.split("/")[1]!.replace(/-(gcc|clang)-O\d$/, "")));
  console.log(`\n${cases.length} cases from ${kept.size} programs of ${testsWithCases.size} of ${tests.length} tests; ${duplicates} more were the same code at a higher -O level`);
  for (const [k, n] of [...count].sort()) console.log(`  ${k}: ${n}`);
  for (const [k, list] of [...skips].sort()) console.log(`  program skipped, ${k}: ${list.length} (${list.slice(0, 6).map((j) => j.name).join(", ")}${list.length > 6 ? ", …" : ""})`);
  for (const [k, fns] of [...dropped].sort()) console.log(`  function dropped, ${k}: ${fns.length} (${fns.slice(0, 8).join(", ")}${fns.length > 8 ? ", …" : ""})`);
  console.log(`manifest: ${writeManifest(dataset, cases)}`);
  return cases;
}

async function addReferences() {
  const tools = (flag("--refs") ?? "ida,ghidra").split(",");
  const json = (binary: string, tool: string) => join(dir, "refs", `${basename(binary)}.${tool}.json`);
  const binaries = new Map<string, string[]>();
  for (const c of cases) binaries.set(c.binary, [...(binaries.get(c.binary) ?? []), c.address]);
  const refJobs: RefJob[] = [...binaries].map(([binary, addresses]) => ({ binary, addresses }));
  // references() keeps an existing output; one made for other addresses is stale.
  for (const j of refJobs) {
    for (const tool of tools) {
      const f = json(j.binary, tool);
      if (!existsSync(f)) continue;
      let addresses: Record<string, unknown> = {};
      try {
        addresses = JSON.parse(readFileSync(f, "utf8"));
      } catch {}
      if (!j.addresses.every((a) => a in addresses)) rmSync(f);
    }
  }
  const t0 = Date.now();
  const timed = async (label: string, p: Promise<unknown>) => {
    await p;
    console.log(`${label} done in ${((Date.now() - t0) / 60000).toFixed(1)} min`);
  };
  // Each Ghidra run imports GHIDRA_BATCH binaries, well inside references()'s time limit for one run.
  const ghidraShare = async (share: RefJob[]) => {
    for (let i = 0; i < share.length; i += GHIDRA_BATCH) await references(dataset, share.slice(i, i + GHIDRA_BATCH), { ida: false });
  };
  const ghidraRuns = Number(flag("--ghidra-jobs") ?? 2);
  await Promise.all([
    ...(tools.includes("ghidra") ? Array.from({ length: ghidraRuns }, (_, k) => timed(`Ghidra ${k + 1}/${ghidraRuns}`, ghidraShare(refJobs.filter((_, i) => i % ghidraRuns === k)))) : []),
    ...(tools.includes("ida") ? [timed("IDA", references(dataset, refJobs, { ghidra: false, idaParallel: Number(flag("--ida-jobs") ?? 4) }))] : []),
  ]);
  // Every reference on disk, whichever run made it, on the manifest as it is now: IDA and
  // Ghidra may run as separate processes.
  const latest = loadDataset(dataset);
  attachReferences(latest);
  console.log(`references: ${latest.filter((c) => c.refs?.ida).length} cases with IDA, ${latest.filter((c) => c.refs?.ghidra).length} with Ghidra, of ${latest.length}`);
  console.log(`manifest: ${writeManifest(dataset, latest)}`);
}
