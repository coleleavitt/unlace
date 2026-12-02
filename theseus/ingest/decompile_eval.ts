// Ingest HumanEval-Decompile and MBPP-Decompile, the evaluation sets of
// LLM4Decompile (Decompile-Bench), as the datasets `humaneval` and `mbpp`.
//
//   bun theseus/ingest/decompile_eval.ts <humaneval|mbpp> [--opts O0,O2] [--no-refs] [--ida-jobs N] [--ghidra-jobs N]
//
// Every row is one program: func_dep (headers, types, helpers) + func (func0) +
// test (main with asserts). A C row is built with gcc and with clang at the
// row's -O level, a C++ row with g++; func0 of each binary is one case. A C case
// carries the row's test as its exec harness and is kept only when the harness
// passes with the source's own func0; C++ cases are judge-only.
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, DATASETS, datasetDir, functionSymbols, pool, references, strip, writeManifest } from "./common.ts";

const URL_BASE = "https://raw.githubusercontent.com/albertan017/LLM4Decompile/main/decompile-bench/data";
const OPTS = ["O0", "O1", "O2", "O3"];
/** How the target builds the harness (theseus/harness/exec.ts); the sanity check builds it the same way. */
const HARNESS_CFLAGS = ["-O0", "-w", "-fno-strict-aliasing"];
const TEST_TIMEOUT_MS = 10_000;

interface Row {
  index: number;
  func_name: string;
  func_dep: string;
  func: string;
  test: string;
  opt: string;
  language: "c" | "cpp";
}

interface Build {
  row: Row;
  compiler: "gcc" | "clang" | "g++";
  name: string;
}

type Built = { case: CorpusCase } | { drop: string; detail: string };

// ---- C structure ----------------------------------------------------------------

/** `src` with comments and the contents of string and character literals blanked, offsets kept. */
function mask(src: string): string {
  const out = src.split("");
  let i = 0;
  const blank = (from: number, to: number) => {
    for (let k = from; k < to; k++) if (out[k] !== "\n") out[k] = " ";
  };
  while (i < src.length) {
    if (src.startsWith("//", i)) {
      const end = src.indexOf("\n", i);
      const j = end < 0 ? src.length : end;
      blank(i, j);
      i = j;
    } else if (src.startsWith("/*", i)) {
      const end = src.indexOf("*/", i + 2);
      const j = end < 0 ? src.length : end + 2;
      blank(i, j);
      i = j;
    } else if (src[i] === '"' || src[i] === "'") {
      const q = src[i];
      let j = i + 1;
      while (j < src.length && src[j] !== q && src[j] !== "\n") j += src[j] === "\\" ? 2 : 1;
      blank(i + 1, Math.min(j, src.length));
      i = j + 1;
    } else i++;
  }
  return out.join("");
}

interface FunctionDef {
  name: string;
  /** The declarator before the body, comments removed. */
  head: string;
  bodyStart: number;
  bodyEnd: number;
}

/** The top-level function definitions of a C file. */
function functionDefs(src: string): FunctionDef[] {
  const m = mask(src);
  const defs: FunctionDef[] = [];
  let depth = 0;
  let headStart = 0;
  let bodyStart = 0;
  for (let i = 0; i < m.length; i++) {
    const c = m[i];
    if (depth === 0 && c === "#" && m.slice(headStart, i).trim() === "") {
      // A preprocessor line, with its continuations.
      while (i < m.length && !(m[i] === "\n" && m[i - 1] !== "\\")) i++;
      headStart = i + 1;
    } else if (c === "{") {
      if (depth++ === 0) bodyStart = i;
    } else if (c === "}" && --depth === 0) {
      const head = m.slice(headStart, bodyStart).replace(/\s+/g, " ").trim();
      const name = head.match(/(\w+)\s*\((?:[^()]|\([^()]*\))*\)$/)?.[1];
      if (name && head.endsWith(")")) {
        defs.push({ name, head, bodyStart, bodyEnd: i + 1 });
        headStart = i + 1;
      }
    } else if (c === ";" && depth === 0) headStart = i + 1;
  }
  return defs;
}

/** `src` with every function body replaced by `;`: what a separate translation unit sees of its helpers. */
function declarationsOnly(src: string): string {
  let out = src;
  for (const d of functionDefs(src).reverse()) out = `${out.slice(0, d.bodyStart).trimEnd()};${out.slice(d.bodyEnd)}`;
  return out;
}

// ---- building ---------------------------------------------------------------------

function features(b: Build, size: number, calls: Calls, exec: boolean, dataset: string): Record<string, boolean> {
  const body = mask(b.row.func);
  const f: Record<string, boolean> = {
    [`dataset_${dataset}`]: true,
    [`lang_${b.row.language}`]: true,
    [`compiler_${b.compiler === "clang" ? "clang" : "gcc"}`]: true,
    [`opt_${b.row.opt}`]: true,
    has_loop: /\b(for|while)\s*\(|\bdo\s*\{/.test(body),
    has_switch: /\bswitch\s*\(/.test(body),
    has_recursion: (body.match(/\bfunc0\s*\(/g) ?? []).length > 1,
    uses_float: /\b(float|double)\b/.test(body),
    calls_libc: calls.libc,
    calls_local: calls.local.size > 0,
    [size < 128 ? "size_small" : size < 512 ? "size_medium" : "size_large"]: true,
    has_exec: exec,
  };
  return Object.fromEntries(Object.entries(f).filter(([, v]) => v));
}

interface Calls {
  /** func0 calls an import (through the PLT): libc, libm or libstdc++. */
  libc: boolean;
  /** The other functions of the binary func0 calls or jumps to. */
  local: Set<string>;
}

async function callsOf(binary: string, symbol: string): Promise<Calls> {
  const r = await run(["objdump", "-d", "--no-show-raw-insn", `--disassemble=${symbol}`, binary], { cwd: tmpdir(), tail: 100_000 });
  const calls: Calls = { libc: false, local: new Set() };
  for (const line of r.output.split("\n")) {
    const target = line.match(/\t(?:call|jmp)\S*\s.*<([^>]+)>\s*$/)?.[1];
    if (!target) continue;
    if (target.includes("@")) calls.libc = true;
    else if (!target.startsWith(`${symbol}+`) && target !== symbol) calls.local.add(target);
  }
  return calls;
}

/**
 * func0's symbol and address. C++ mangles it (_Z5func0…); a template func0 has only weak
 * instantiations, of which the one at the lowest address is taken.
 */
async function func0Symbol(binary: string, language: Row["language"]): Promise<{ symbol: string; address: string; template: boolean } | undefined> {
  const symbols = await functionSymbols(binary);
  if (language === "c") return symbols.has("func0") ? { symbol: "func0", address: symbols.get("func0")!, template: false } : undefined;
  const lowest = (xs: [string, string][]) => xs.sort((a, b) => parseInt(a[1], 16) - parseInt(b[1], 16))[0];
  // Not a part the compiler split off (_Z5func0….cold, ….part.0), which can sit below func0.
  const plain = lowest([...symbols].filter(([s]) => s.startsWith("_Z5func0") && !s.includes(".")));
  if (plain) return { symbol: plain[0], address: plain[1], template: false };
  const r = await run(["nm", "--defined-only", binary], { cwd: tmpdir(), tail: 1_000_000 });
  const weak = lowest(r.output.split("\n").flatMap((l) => {
    const m = l.match(/^([0-9a-f]+)\s+[Ww]\s+(_Z5func0I[^\s.]+)$/);
    return m ? [[m[2]!, `0x${m[1]!.replace(/^0+(?=.)/, "")}`] as [string, string]] : [];
  }));
  return weak && { symbol: weak[0], address: weak[1], template: true };
}

async function symbolSize(binary: string, symbol: string): Promise<number> {
  const r = await run(["nm", "-S", "--defined-only", binary], { cwd: tmpdir(), tail: 1_000_000 });
  for (const line of r.output.split("\n")) {
    const m = line.match(/^[0-9a-f]+\s+([0-9a-f]+)\s+[TtWw]\s+(\S+)$/);
    if (m && m[2] === symbol) return parseInt(m[1]!, 16);
  }
  return 0;
}

const firstLines = (s: string) => s.split("\n").slice(0, 6).join("\n");

async function build(dataset: string, b: Build): Promise<Built> {
  const dir = datasetDir(dataset);
  const unstripped = join(dir, "unstripped", b.name);
  const stripped = join(dir, "bin", b.name);
  const work = mkdtempSync(join(tmpdir(), "theseus-dce-"));
  try {
    const ext = b.row.language === "c" ? "c" : "cpp";
    writeFileSync(join(work, `prog.${ext}`), `${b.row.func_dep}\n${b.row.func}\n${b.row.test}\n`);
    // A program that uses OpenSSL (HumanEval/162's MD5 in C++) links libcrypto.
    const libs = ["-lm", ...(/#include\s*<openssl\//.test(b.row.func_dep + b.row.test) ? ["-lcrypto"] : [])];
    const cc = await run([b.compiler, `-${b.row.opt}`, "-o", unstripped, `prog.${ext}`, ...libs], { cwd: work, tail: 20 });
    if (!cc.ok) return { drop: "compile", detail: firstLines(cc.output) };

    const sym = await func0Symbol(unstripped, b.row.language);
    if (!sym) return { drop: "no_func0", detail: "" };
    const { symbol, address } = sym;
    if (!(await strip(unstripped, stripped))) return { drop: "strip", detail: "" };

    let exec: CorpusCase["exec"];
    if (b.row.language === "c") {
      const def = functionDefs(b.row.func).find((d) => d.name === "func0");
      if (!def) return { drop: "no_prototype", detail: "" };
      const harness = `${b.row.func_dep}\n${def.head};\n\n${b.row.test}\n`;
      exec = { harness, ldflags: ["-lm"], timeout_ms: TEST_TIMEOUT_MS };
      // The oracle's sanity check: the harness with the source's own func0, built as its own unit.
      writeFileSync(join(work, "harness.c"), harness);
      writeFileSync(join(work, "func.c"), `${declarationsOnly(b.row.func_dep)}\n${b.row.func}\n`);
      const ch = await run(["cc", "-c", ...HARNESS_CFLAGS, "harness.c", "-o", "harness.o"], { cwd: work, tail: 20 });
      if (!ch.ok) return { drop: "harness_build", detail: firstLines(ch.output) };
      const cf = await run([b.compiler, "-c", `-${b.row.opt}`, "-w", "func.c", "-o", "func.o"], { cwd: work, tail: 20 });
      if (!cf.ok) return { drop: "func_build", detail: firstLines(cf.output) };
      const link = await run(["cc", "-o", "t", "func.o", "harness.o", "-lm"], { cwd: work, tail: 20 });
      if (!link.ok) return { drop: "link", detail: firstLines(link.output) };
      const t = await run(["timeout", "-s", "KILL", String(TEST_TIMEOUT_MS / 1000), "./t"], { cwd: work, tail: 20 });
      if (!t.ok) {
        // Whether the test also fails as the one program it was written as, or only split in two units.
        const whole = await run(["timeout", "-s", "KILL", String(TEST_TIMEOUT_MS / 1000), unstripped], { cwd: work, tail: 20 });
        return { drop: whole.ok ? "test_fails_split" : "test_fails", detail: firstLines(t.output) || "nonzero exit" };
      }
    }

    const size = await symbolSize(unstripped, symbol);
    const calls = await callsOf(unstripped, symbol);
    // The harness defines the source's helpers; a local function it cannot define (a
    // compiler clone such as func0.part.0, a header's static wrapper) leaves the case judge-only.
    const helpers = new Set(functionDefs(b.row.func_dep).map((d) => d.name));
    if ([...calls.local].some((f) => !helpers.has(f))) exec = undefined;
    return {
      case: {
        id: `${dataset}/${b.name}`,
        dataset,
        binary: stripped,
        address,
        function: "func0",
        unstripped,
        language: b.row.language,
        compiler: b.compiler,
        opt: b.row.opt,
        size,
        source: b.row.func,
        context: b.row.func_dep,
        ...(exec ? { exec } : {}),
        features: { ...features(b, size, calls, !!exec, dataset), ...(sym.template ? { template: true } : {}) },
      },
    };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

// ---- main -----------------------------------------------------------------------

function flag(name: string): string | undefined {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

const dataset = process.argv[2];
if (dataset !== "humaneval" && dataset !== "mbpp") {
  console.error("usage: bun theseus/ingest/decompile_eval.ts <humaneval|mbpp> [--opts O0,O2] [--no-refs] [--ida-jobs N] [--ghidra-jobs N]");
  process.exit(2);
}
const opts = (flag("--opts") ?? OPTS.join(",")).split(",");
const raw = join(DATASETS, "raw", `${dataset}-decompile.json`);
if (!existsSync(raw)) {
  mkdirSync(join(DATASETS, "raw"), { recursive: true });
  const dl = await run(["curl", "-sSfL", "-o", raw, `${URL_BASE}/${dataset}-decompile.json`], { cwd: tmpdir() });
  if (!dl.ok) throw new Error(`download failed: ${dl.output}`);
}
const rows = JSON.parse(readFileSync(raw, "utf8")) as Row[];
// Rows come task by task, four -O levels each, the C++ rows first and the C rows after.
const base = { c: Math.min(...rows.filter((r) => r.language === "c").map((r) => r.index)), cpp: Math.min(...rows.filter((r) => r.language === "cpp").map((r) => r.index)) };

const builds: Build[] = [];
for (const row of rows) {
  if (!opts.includes(row.opt) || row.func_name !== "func0") continue;
  const task = Math.floor((row.index - base[row.language]) / 4);
  const compilers = row.language === "c" ? (["gcc", "clang"] as const) : (["g++"] as const);
  for (const compiler of compilers) {
    const tag = compiler === "g++" ? "gxx" : compiler;
    builds.push({ row, compiler, name: `${String(task).padStart(3, "0")}-${row.language}-${tag}-${row.opt}` });
  }
}
builds.sort((a, b) => a.name.localeCompare(b.name));

const dir = datasetDir(dataset);
mkdirSync(join(dir, "bin"), { recursive: true });
mkdirSync(join(dir, "unstripped"), { recursive: true });
let t0 = Date.now();
const results = await pool(builds, 20, (b) => build(dataset, b));
console.log(`built ${builds.length} binaries in ${((Date.now() - t0) / 1000).toFixed(0)} s`);

const cases: CorpusCase[] = [];
const drops = new Map<string, Build[]>();
results.forEach((r, i) => {
  if ("case" in r) cases.push(r.case);
  else {
    const key = `${r.drop} ${builds[i]!.compiler}`;
    drops.set(key, [...(drops.get(key) ?? []), builds[i]!]);
    if ((drops.get(key)?.length ?? 0) <= 3) console.log(`drop ${builds[i]!.name}: ${r.drop}\n  ${r.detail.replaceAll("\n", "\n  ")}`);
  }
});
// Only the cases' binaries stay: not a dropped build's, nor one of an -O level left out this time.
const kept = new Set(cases.map((c) => c.binary.split("/").pop()!));
for (const sub of ["bin", "unstripped"]) for (const f of readdirSync(join(dir, sub))) if (!kept.has(f)) rmSync(join(dir, sub, f), { force: true });

const count = new Map<string, number>();
for (const c of cases) count.set(`${c.language} ${c.compiler} ${c.opt}`, (count.get(`${c.language} ${c.compiler} ${c.opt}`) ?? 0) + 1);
console.log(`\n${cases.length} cases of ${builds.length} builds`);
for (const [k, n] of [...count].sort()) console.log(`  ${k}: ${n}`);
const judgeOnly = cases.filter((c) => c.language === "c" && !c.exec);
console.log(`  C cases without exec (func0 calls a local function the harness cannot define): ${judgeOnly.length} (${judgeOnly.slice(0, 8).map((c) => c.id).join(", ")})`);
for (const [k, list] of [...drops].sort()) console.log(`  dropped ${k}: ${list.length} (${list.slice(0, 8).map((b) => b.name).join(", ")}${list.length > 8 ? ", …" : ""})`);
console.log(`manifest: ${writeManifest(dataset, cases)}`);

if (!process.argv.includes("--no-refs")) {
  // IDA runs one process per binary; Ghidra imports many binaries in one JVM, so the
  // binaries are split over a few JVMs that run next to IDA.
  const jobs = cases.map((c) => ({ binary: c.binary, addresses: [c.address] }));
  // references() keeps an existing output; one made for another address is stale.
  for (const c of cases) {
    for (const tool of ["ida", "ghidra"]) {
      const json = join(dir, "refs", `${c.binary.split("/").pop()}.${tool}.json`);
      if (existsSync(json) && !(c.address in JSON.parse(readFileSync(json, "utf8")))) rmSync(json);
    }
  }
  const idaJobs = Number(flag("--ida-jobs") ?? 8);
  const ghidraJobs = Number(flag("--ghidra-jobs") ?? 4);
  const size = Math.ceil(jobs.length / ghidraJobs);
  const chunks = Array.from({ length: ghidraJobs }, (_, k) => jobs.slice(k * size, (k + 1) * size)).filter((c) => c.length);
  t0 = Date.now();
  const timed = async <T>(label: string, p: Promise<T>) => {
    const r = await p;
    console.log(`${label} done in ${((Date.now() - t0) / 60000).toFixed(1)} min`);
    return r;
  };
  const [ida, ...ghidra] = await Promise.all([
    timed("IDA", references(dataset, jobs, { ghidra: false, idaParallel: idaJobs })),
    ...chunks.map((chunk, k) => timed(`Ghidra ${k + 1}/${chunks.length}`, references(dataset, chunk, { ida: false }))),
  ]);
  let missing = 0;
  for (const c of cases) {
    c.refs = { ...ida.get(c.binary), ...ghidra.find((m) => m.has(c.binary))?.get(c.binary) };
    if (!c.refs.ida || !c.refs.ghidra) missing++;
  }
  console.log(`references: ${cases.length - missing} cases with both, ${missing} missing one`);
  console.log(`manifest: ${writeManifest(dataset, cases)}`);
}
