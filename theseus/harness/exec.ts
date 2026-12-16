// The execution oracle: unlace's C for one function, built and linked against
// the case's own test harness, then run. A case from a compiler's test suite
// has no harness: the program it came from is the test (see programTest).
//
// `decomp_all` prints the function as bare C, so this file prepends a minimal
// prelude and declares the callees and globals the code names by address. The function is renamed to its source name, the callees it calls by
// address are renamed from the unstripped binary's symbols, and every global
// `dat_<addr>` is defined from the binary's own bytes. A global whose bytes hold
// a relocated pointer cannot be copied faithfully, so such a case is skipped
// rather than failed.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "theseus";
import type { CorpusCase, ProgramRun, ProgramTest, SuiteTest } from "./corpus.ts";

export type ExecStatus = "pass" | "fail" | "build_error" | "skipped";

export interface ExecResult {
  status: ExecStatus;
  /** What a reader needs: the compiler error, the failing test's output, or why the case was skipped. */
  detail: string;
  /** For build_error: a short class of the first error, e.g. "undeclared:CARRY8". */
  errorClass?: string;
}

interface Segment {
  vaddr: number;
  offset: number;
  filesz: number;
  memsz: number;
  writable: boolean;
}

const elfInfo = new Map<string, { segments: Segment[]; relocs: number[]; symbols: { addr: number; name: string; func: boolean }[]; file?: Buffer }>();

async function info(binary: string) {
  let e = elfInfo.get(binary);
  if (e) return e;
  const segs = await run(["readelf", "-lW", binary], { cwd: "/tmp", tail: 400 });
  const segments: Segment[] = [];
  for (const line of segs.output.split("\n")) {
    const m = line.match(/^\s*LOAD\s+0x([0-9a-f]+)\s+0x([0-9a-f]+)\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+0x([0-9a-f]+)\s+(.*?)\s+0x/);
    if (m) segments.push({ offset: parseInt(m[1]!, 16), vaddr: parseInt(m[2]!, 16), filesz: parseInt(m[3]!, 16), memsz: parseInt(m[4]!, 16), writable: m[5]!.includes("W") });
  }
  const rel = await run(["readelf", "-rW", binary], { cwd: "/tmp", tail: 1_000_000 });
  const relocs = rel.output
    .split("\n")
    .map((l) => l.match(/^([0-9a-f]{8,16})\s+[0-9a-f]+\s+R_/)?.[1])
    .filter((s): s is string => !!s)
    .map((s) => parseInt(s, 16))
    .sort((a, b) => a - b);
  const nm = await run(["nm", "--defined-only", "-n", binary], { cwd: "/tmp", tail: 1_000_000 });
  const symbols = nm.output
    .split("\n")
    .map((l) => l.match(/^([0-9a-f]+)\s+(\w)\s+(\S+)$/))
    .filter((m): m is RegExpMatchArray => !!m)
    .map((m) => ({ addr: parseInt(m[1]!, 16), name: m[3]!, func: /[Tt]/.test(m[2]!) }));
  e = { segments, relocs, symbols };
  elfInfo.set(binary, e);
  return e;
}

/** The bytes of a global at `addr`: up to the next symbol, at most 4 KiB, zeros past the file image (.bss). */
async function globalBytes(binary: string, addr: number): Promise<{ bytes: Uint8Array; relocated: boolean } | null> {
  const e = await info(binary);
  const seg = e.segments.find((s) => addr >= s.vaddr && addr < s.vaddr + s.memsz);
  if (!seg) return null;
  const nextSym = e.symbols.find((s) => s.addr > addr)?.addr ?? Infinity;
  const end = Math.min(addr + 4096, seg.vaddr + seg.memsz, nextSym);
  const len = Math.max(1, end - addr);
  const file = (e.file ??= readFileSync(binary));
  const out = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    const va = addr + i;
    if (va < seg.vaddr + seg.filesz) out[i] = file[seg.offset + (va - seg.vaddr)]!;
  }
  const relocated = e.relocs.some((r) => r + 8 > addr && r < addr + len);
  return { bytes: out, relocated };
}

/** The compiler's first error as a class; `local` holds the names of the case's own functions (renamed from sub_ addresses), which are one class however they are named. */
function errorClass(stderr: string, local: Set<string> = new Set()): string {
  const first = stderr.split("\n").find((l) => /error:/.test(l)) ?? stderr.split("\n")[0] ?? "";
  const msg = first.replace(/^.*?error:\s*/, "");
  const named = msg.match(/[‘'`]([A-Za-z_]\w*)[’'`]/)?.[1];
  const ident = named && local.has(named) ? "local_function" : named;
  const kind = msg
    .replace(/[‘'`][^’'`]*[’'`]/g, "X")
    .replace(/\d+/g, "N")
    .replace(/[^a-z ]/gi, " ")
    .trim()
    .split(/\s+/)
    .slice(0, 5)
    .join("_")
    .toLowerCase();
  // Name the identifier only when it is something unlace emits by name (a helper macro, a core type, an
  // intrinsic, a function it calls without declaring), not one of its variables.
  if (ident && /implicit_declaration/.test(kind)) return `${kind}:${ident.replace(/^(_mm\d*_|__builtin_)\w+$/, "$1*")}`;
  return ident && /^[A-Z][A-Z0-9_]+$|^(undefined|float|int|uint|xunknown)\d*$|^local_function$/.test(ident) ? `${kind}:${ident}` : kind;
}

/** How unlace's unit and the harness are compiled. */
const cflagsOf = (c: CorpusCase) => ["-O0", "-w", "-fno-strict-aliasing", ...(c.exec?.cflags ?? [])];

/** unlace's C for one function, compiled as the tests link it: its objects, in `dir`. */
export interface Unit {
  /** unlace's function and the globals it names by address. */
  objects: string[];
}

/**
 * Decompile the case's function into `dir` and build it: the function and its callees
 * renamed, every `dat_<addr>` global defined from the binary's bytes. `options` are
 * extra unlace arguments (`--option NAME VALUE` pairs) for the decompile.
 */
/**
 * `unlace decomp_all <args>` with stdout written to `outFile` and read back whole: `code`
 * is the C alone, never the notes the run prints on stderr nor a tail of a large output;
 * `output` is the run's own report (stderr) for diagnostics.
 */
export async function decompAll(unlace: string, args: string[], outFile: string, opts: { cwd: string; env: Record<string, string> }): Promise<{ ok: boolean; code: string; output: string }> {
  rmSync(outFile, { force: true });
  const r = await run(["sh", "-c", 'out="$1"; shift; exec "$@" > "$out"', "sh", outFile, unlace, "decomp_all", ...args], { ...opts, tail: 200 });
  return { ok: r.ok, code: existsSync(outFile) ? readFileSync(outFile, "utf8") : "", output: r.output };
}

export const PRELUDE = `#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <math.h>
`;

let preludeNames: Set<string> | undefined;

/** The functions the prelude's own headers declare: a callee renamed to one of them keeps that prototype. */
async function declaredByPrelude(): Promise<Set<string>> {
  if (!preludeNames) {
    const r = await run(["sh", "-c", 'printf "%s" "$1" | cc -E -P -', "sh", PRELUDE], { cwd: "/tmp", tail: 10_000_000 });
    preludeNames = new Set(r.output.match(/\b[A-Za-z_]\w*(?=\s*\()/g) ?? []);
  }
  return preludeNames;
}

/**
 * Declarations for the names the code uses by address. A function the code itself defines
 * is declared with its own signature (the line after its `// Function:` header, before the
 * `{` of its body), so a later definition cannot conflict; any other callee is `extern long`.
 */
export function declarations(code: string): string {
  const out: string[] = [];
  const defined = new Set<string>();
  for (const m of code.matchAll(/^\/\/ Function: (\S+) @ \S+\n([^\n{]+)\n\{/gm)) {
    defined.add(m[1]);
    // The printer may end a signature with a `// warning` comment; the `;` goes before it.
    out.push(`${m[2].replace(/\s*\/\/.*$/, "").trim()};`);
  }
  for (const f of new Set(code.match(/\b(?:null)?sub_[0-9a-f]+\b/g) ?? [])) if (!defined.has(f)) out.push(`extern long ${f}();`);
  for (const g of new Set(code.match(/\b(?:dat|s)_[0-9a-f]{4,}\b/g) ?? [])) out.push(`extern unsigned char ${g}[];`);
  return out.join("\n") + "\n";
}

export async function buildUnit(unlace: string, c: CorpusCase, dir: string, env: Record<string, string>, options: string[] = []): Promise<Unit | ExecResult> {
  if (!c.function) return { status: "skipped", detail: "no source name" };
  const dp = await decompAll(unlace, [c.binary, "--addr", c.address, "--max-fn-seconds", "60", ...options], join(dir, "decomp.c"), { cwd: dir, env });
  const cFile = "f.c";
  if (!dp.ok || !dp.code.includes("// Function:")) return { status: "build_error", detail: `decomp_all failed:\n${dp.output}`, errorClass: "decompile_failed" };
  mkdirSync(join(dir, "u"), { recursive: true });
  let code = dp.code;
  const own = code.match(/\/\/ Function: (\S+) @/)?.[1];
  if (!own) return { status: "skipped", detail: "no function in the export" };
  if (/\(error:/.test(code.split("\n").find((l) => l.startsWith("// Function:")) ?? "")) return { status: "skipped", detail: "unlace failed on the function" };
  if (c.exec && "object" in c.exec) return programTest({ ...c, exec: c.exec, function: c.function }, dir, { cFile, code, own });

  // Names: the function itself, then its callees by address. The callees are declared
  // while they still carry their `sub_<addr>` names, and the declarations follow each rename.
  let decls = "";
  const rename = (from: string, to: string) => {
    const re = new RegExp(`\\b${from}\\b`, "g");
    code = code.replace(re, to);
    decls = decls.replace(re, to);
  };
  rename(own, c.function);
  decls = declarations(code);
  const local = new Set([c.function]);
  const symbolsOf = c.unstripped ? (await info(c.unstripped)).symbols : [];
  // unlace names an entry `sub_<addr>`, or `nullsub_<addr>` when its body is a bare return.
  for (const callee of new Set(code.match(/\b(?:null)?sub_[0-9a-f]+\b/g) ?? [])) {
    const addr = parseInt(callee.slice(callee.indexOf("_") + 1), 16);
    const sym = symbolsOf.find((s) => s.func && s.addr === addr);
    if (!sym) return { status: "skipped", detail: `calls ${callee}, which has no name to link against` };
    if ((await declaredByPrelude()).has(sym.name)) decls = decls.replace(new RegExp(`^extern long ${callee}\\(\\);\\n`, "m"), "");
    rename(callee, sym.name);
    local.add(sym.name);
  }
  writeFileSync(join(dir, "u", cFile), PRELUDE + decls + code);

  // Globals named by address, defined from the binary's bytes.
  const globals = [...new Set(code.match(/\bdat_[0-9a-f]+\b/g) ?? [])];
  const data: string[] = [];
  for (const g of globals) {
    const b = await globalBytes(c.unstripped ?? c.binary, parseInt(g.slice(4), 16));
    if (!b) return { status: "skipped", detail: `${g} is outside the image` };
    if (b.relocated) return { status: "skipped", detail: `${g} holds a relocated pointer` };
    data.push(`__attribute__((aligned(16))) unsigned char ${g}[${b.bytes.length}] = {${[...b.bytes].join(",")}};`);
  }
  writeFileSync(join(dir, "data.c"), data.join("\n") + "\n");

  const cu = await run(["cc", "-c", "-std=gnu11", ...cflagsOf(c), "-I", join(dir, "u"), join(dir, "u", cFile), "-o", join(dir, "u.o")], { cwd: dir, tail: 30 });
  if (!cu.ok) return { status: "build_error", detail: cu.output, errorClass: errorClass(cu.output, local) };
  const cd = await run(["cc", "-c", "-w", join(dir, "data.c"), "-o", join(dir, "data.o")], { cwd: dir, tail: 30 });
  if (!cd.ok) return { status: "skipped", detail: `the data does not build:\n${cd.output}` };
  return { objects: [join(dir, "u.o"), join(dir, "data.o")] };
}

/** `options` are extra unlace arguments (`--option NAME VALUE` pairs) for the decompile. */
export async function execCase(unlace: string, c: CorpusCase, scratch: string, env: Record<string, string>, options: string[] = []): Promise<ExecResult> {
  if (!c.exec || !c.function) return { status: "skipped", detail: "no test" };
  const test = c.exec;
  const dir = join(scratch, `exec-${createHash("sha256").update(`${unlace}\0${c.id}\0${options.join(" ")}`).digest("hex").slice(0, 16)}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  try {
    const unit = await buildUnit(unlace, c, dir, env, options);
    if ("status" in unit) return unit;
    if (!("harness" in test)) return { status: "skipped", detail: "a program test is run by buildUnit" };
    writeFileSync(join(dir, "harness.c"), test.harness);
    const ch = await run(["cc", "-c", ...cflagsOf(c), join(dir, "harness.c"), "-o", join(dir, "harness.o")], { cwd: dir, tail: 30 });
    if (!ch.ok) return { status: "skipped", detail: `the harness does not build:\n${ch.output}` };
    const link = await run(["cc", "-o", join(dir, "t"), unit.objects[0]!, join(dir, "harness.o"), ...unit.objects.slice(1), "-lm", ...(test.ldflags ?? [])], { cwd: dir, tail: 30 });
    if (!link.ok) {
      // An unresolved name is the harness's gap (a helper it does not define), not unlace's.
      if (/undefined reference/.test(link.output)) return { status: "skipped", detail: `link:\n${link.output}` };
      return { status: "build_error", detail: link.output, errorClass: `link_${errorClass(link.output)}` };
    }
    const seconds = String(Math.ceil((test.timeout_ms ?? 10_000) / 1000));
    const t = await run(["timeout", "-s", "KILL", seconds, join(dir, "t")], { cwd: dir, tail: 30 });
    return t.ok ? { status: "pass", detail: "" } : { status: "fail", detail: t.output || "nonzero exit" };
  } finally {
    if (!process.env.THESEUS_KEEP_EXEC) rmSync(dir, { recursive: true, force: true });
  }
}

// ---- the program as the test ---------------------------------------------------

type ProgramCase = CorpusCase & { exec: ProgramTest; function: string };

interface ProgramUnit {
  cFile: string;
  code: string;
  /** unlace's name for the function, sub_<addr>. */
  own: string;
}

const symbolTables = new Map<string, Promise<{ addr: number; size: number; name: string }[]>>();

/** An executable's symbols with their sizes, by address. */
function sizedSymbols(binary: string) {
  let s = symbolTables.get(binary);
  if (!s) {
    s = run(["nm", "-S", "--defined-only", "-n", binary], { cwd: "/tmp", tail: 1_000_000 }).then((r) =>
      r.output
        .split("\n")
        .map((l) => l.match(/^([0-9a-f]+)\s+(?:([0-9a-f]+)\s+)?\w\s+(\S+)$/))
        .filter((m): m is RegExpMatchArray => !!m)
        .map((m) => ({ addr: parseInt(m[1]!, 16), size: m[2] ? parseInt(m[2], 16) : 0, name: m[3]! })),
    );
    symbolTables.set(binary, s);
  }
  return s;
}

/** An object file's defined symbols: name -> section and offset. */
async function objectSymbols(object: string): Promise<Map<string, { section: string; value: number }>> {
  const sh = await run(["readelf", "-SW", object], { cwd: "/tmp", tail: 100_000 });
  const sections = new Map<string, string>();
  for (const l of sh.output.split("\n")) {
    const m = l.match(/^\s*\[\s*(\d+)\]\s+(\S+)/);
    if (m && m[1] !== "0") sections.set(m[1]!, m[2]!);
  }
  const st = await run(["readelf", "-sW", object], { cwd: "/tmp", tail: 1_000_000 });
  const out = new Map<string, { section: string; value: number }>();
  for (const l of st.output.split("\n")) {
    const m = l.match(/^\s*\d+:\s+([0-9a-f]+)\s+(?:0x[0-9a-f]+|\d+)\s+(?:FUNC|OBJECT|NOTYPE)\s+\w+\s+\w+\s+(\d+)\s+(\S+)$/);
    if (m && sections.has(m[2]!)) out.set(m[3]!, { section: sections.get(m[2]!)!, value: parseInt(m[1]!, 16) });
  }
  return out;
}

/**
 * The program, with the case's function weakened and `objcopy` applied to its
 * object, linked with `objects` and run as the test suite runs it: once, or
 * under its tests in the suite (runSuite). The ingest runs it too: with no
 * objects the original function runs and the case must pass; with a stub that
 * aborts it must fail, or the program never reaches the function through its
 * symbol.
 */
export async function runProgram(c: ProgramCase, dir: string, objects: string[], objcopy: string[] = []): Promise<ExecResult> {
  const t = c.exec;
  mkdirSync(dir, { recursive: true });
  const program = join(dir, "program.o");
  const oc = await run(["objcopy", `--weaken-symbol=${c.function}`, ...objcopy, t.object, program], { cwd: dir, tail: 30 });
  if (!oc.ok) return { status: "skipped", detail: `objcopy:\n${oc.output}` };
  const link = await run(["cc", "-o", join(dir, "t"), program, ...objects, ...(t.ldflags ?? [])], { cwd: dir, tail: 30 });
  if (!link.ok) {
    const missing = link.output.match(/undefined reference to [`‘']([^'’]+)[’']/)?.[1];
    // A name the oracle gave an alias but the linker did not see is the oracle's gap.
    if (!missing || /^(sub|dat|s)_[0-9a-f]+$/.test(missing)) return { status: "skipped", detail: `link:\n${link.output}` };
    return { status: "build_error", detail: link.output, errorClass: `link_undefined_reference:${missing}` };
  }
  if ("tests" in t) return runSuite(t, join(dir, "t"), dir);
  const seconds = String(Math.ceil((t.timeout_ms ?? 10_000) / 1000));
  const out = join(dir, "out");
  // Output past twice the original's (at least 1 MiB) cannot match: the program is stopped there (SIGXFSZ), not left to fill the disk.
  const blocks = String(Math.max(2048, Math.ceil((2 * statSync(t.expected).size) / 512)));
  // As the LLVM test suite's timeit --append-exitstatus: stdout and stderr in one file, then the exit status.
  await run(
    ["sh", "-c", 'ulimit -c 0; out=$1; in=$2; blocks=$3; shift 3; (ulimit -f "$blocks"; exec "$@") > "$out" 2>&1 < "$in"; echo "exit $?" >> "$out"', "sh", out, t.stdin ?? "/dev/null", blocks, "timeout", "-s", "KILL", seconds, join(dir, "t"), ...(t.args ?? [])],
    { cwd: dir },
  );
  const got = existsSync(out) ? readFileSync(out, "latin1") : "";
  const want = readFileSync(t.expected, "latin1");
  if (sameOutput(got, want, t.tolerance)) return { status: "pass", detail: "" };
  return { status: "fail", detail: outputDifference(got, want) };
}

/** A file a suite's test writes stops growing here (512-byte blocks, 1 GiB): a program that writes without end gets SIGXFSZ instead of filling the disk. */
const SUITE_FILE_BLOCKS = 2 * 1024 * 1024;

/** The suite's tests against the linked program `exe`, in order, up to the first that fails. */
async function runSuite(t: SuiteTest, exe: string, dir: string): Promise<ExecResult> {
  const tree = suiteTree(t, join(dir, "tree"), exe);
  for (const test of t.tests) {
    const r = await runSuiteTest(t, tree, test);
    if (r.status === 0) continue;
    // A test killed at its time limit leaves its directory behind, some of it read-only.
    await run(["chmod", "-R", "u+rwx", tree], { cwd: dir });
    const how = { 77: "skipped, where the original passed", 137: "was killed after the time limit", 153: "was stopped at its file size limit" }[r.status] ?? `failed (exit ${r.status})`;
    return { status: "fail", detail: `${test} ${how}; the end of its output:\n${r.output}` };
  }
  return { status: "pass", detail: "" };
}

/** A copy of the suite's build tree in `dir`, made of links, in which the program's path links to `program`. */
export function suiteTree(t: SuiteTest, dir: string, program: string): string {
  const mirror = (from: string, to: string, path: string[]) => {
    mkdirSync(to, { recursive: true });
    for (const e of readdirSync(from)) {
      if (e !== path[0]) symlinkSync(join(from, e), join(to, e));
      else if (path.length > 1) mirror(join(from, e), join(to, e), path.slice(1));
      else symlinkSync(program, join(to, e));
    }
  };
  mirror(t.tree, dir, t.program.split("/"));
  return dir;
}

/** One test of the suite in the copy `tree`: its exit status (0 passes, 77 skips) and the end of its output. */
export async function runSuiteTest(t: SuiteTest, tree: string, test: string): Promise<{ status: number; output: string }> {
  const seconds = String(Math.ceil((t.timeout_ms ?? 10_000) / 1000));
  const r = await run(
    ["sh", "-c", 'ulimit -c 0; ulimit -f "$1"; log=$2; shift 2; "$@" > "$log" 2>&1 < /dev/null; s=$?; tail -c 3000 "$log"; echo; echo "exit $s"', "sh", String(SUITE_FILE_BLOCKS), `${tree}.log`, "timeout", "-s", "KILL", seconds, "sh", t.runner, test],
    { cwd: tree, tail: 200 },
  );
  return { status: Number(r.output.match(/exit (\d+)\s*$/)?.[1] ?? -1), output: r.output };
}

/** The first line where the output differs from the original's, and how the run ended. */
function outputDifference(got: string, want: string): string {
  const g = got.split("\n");
  const w = want.split("\n");
  let i = 0;
  while (i < g.length && i < w.length && g[i] === w[i]) i++;
  const status = got.match(/exit \d+(?=\n?$)/)?.[0] ?? "no exit status";
  const how = { "exit 137": "killed after the time limit", "exit 134": "aborted (exit 134): a check of the test failed", "exit 153": "stopped at its output limit (exit 153)" }[status] ?? status;
  const cut = (s: string | undefined) => (s === undefined ? "(end of output)" : s.length > 300 ? `${s.slice(0, 300)}…` : s);
  return `the program ${how}; its output differs from the original's at line ${i + 1}:\n  original: ${cut(w[i])}\n  unlace's: ${cut(g[i])}`;
}

const NUMBER = /[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?/y;

/**
 * The outputs are the same; with a tolerance, as fpcmp: numbers at the same place
 * may differ by it, and runs of blanks by their length (a sign takes a blank's place).
 */
export function sameOutput(got: string, want: string, tolerance?: ProgramRun["tolerance"]): boolean {
  if (got === want) return true;
  if (!tolerance) return false;
  let i = 0;
  let j = 0;
  const number = (s: string, at: number) => {
    NUMBER.lastIndex = at;
    return NUMBER.exec(s)?.[0];
  };
  const blank = (c: string | undefined) => c === " " || c === "\t";
  while (i < got.length && j < want.length) {
    const sign = (c: string | undefined) => c === "+" || c === "-";
    if ((blank(got[i]) && (blank(want[j]) || sign(want[j]))) || (blank(want[j]) && sign(got[i]))) {
      while (blank(got[i])) i++;
      while (blank(want[j])) j++;
      continue;
    }
    const a = number(got, i);
    const b = number(want, j);
    if (a !== undefined && b !== undefined) {
      const x = Number(a);
      const y = Number(b);
      const diff = Math.abs(x - y);
      const close = x === y || diff <= (tolerance.absolute ?? 0) || diff <= (tolerance.relative ?? 0) * Math.max(Math.abs(x), Math.abs(y));
      if (!close) return false;
      i += a.length;
      j += b.length;
    } else if (got[i] === want[j]) {
      i++;
      j++;
    } else return false;
  }
  return i === got.length && j === want.length;
}

/**
 * unlace's C for the function, run inside the program it came from. Every name
 * unlace's C gives by address (sub_<addr> callees, dat_<addr> and s_<addr> globals) becomes
 * an alias in the object's copy at the place of the symbol that covers the
 * address, static functions and variables included, so the function calls the
 * program's own functions and shares its state. Bytes no symbol covers are
 * copied as in the harness mode when they are read-only (constants, strings).
 */
async function programTest(c: ProgramCase, dir: string, u: ProgramUnit): Promise<ExecResult> {
  const re = new RegExp(`\\b${u.own}\\b`, "g");
  const code = u.code.replace(re, c.function);
  const exe = c.unstripped ?? c.binary;
  const [symbols, inObject, { segments }] = await Promise.all([sizedSymbols(exe), objectSymbols(c.exec.object), info(exe)]);
  const objcopy: string[] = [];
  const data: string[] = [];
  // Callees and globals named by address (a global's digits run to four or more; a local may be named s_2).
  for (const name of new Set([...(code.match(/\b(?:null)?sub_[0-9a-f]+\b/g) ?? []), ...(code.match(/\b(?:dat|s)_[0-9a-f]{4,}\b/g) ?? [])])) {
    const addr = parseInt(name.slice(name.indexOf("_") + 1), 16);
    const covering = symbols.filter((s) => s.addr <= addr && addr < s.addr + Math.max(s.size, 1) && inObject.has(s.name));
    const sym = covering.find((s) => s.addr === addr) ?? covering[0];
    if (sym) {
      const at = inObject.get(sym.name)!;
      objcopy.push("--add-symbol", `${name}=${at.section}:0x${(at.value + addr - sym.addr).toString(16)},global,${/sub_/.test(name) ? "function" : "object"}`);
      continue;
    }
    if (/sub_/.test(name)) return { status: "skipped", detail: `calls ${name}, which no symbol of the program covers` };
    const b = await globalBytes(exe, addr);
    if (!b) return { status: "skipped", detail: `${name} is outside the image` };
    if (b.relocated) return { status: "skipped", detail: `${name} holds a relocated pointer` };
    if (segments.find((s) => addr >= s.vaddr && addr < s.vaddr + s.memsz)?.writable) return { status: "skipped", detail: `${name} is writable data no symbol covers` };
    data.push(`__attribute__((aligned(16))) unsigned char ${name}[${b.bytes.length}] = {${[...b.bytes].join(",")}};`);
  }
  writeFileSync(join(dir, "u", u.cFile), PRELUDE + declarations(code) + code);
  writeFileSync(join(dir, "data.c"), data.join("\n") + "\n");

  const cflags = ["-O0", "-w", "-fno-strict-aliasing", "-fPIC", ...(c.exec.cflags ?? [])];
  const cu = await run(["cc", "-c", "-std=gnu11", ...cflags, "-I", join(dir, "u"), join(dir, "u", u.cFile), "-o", join(dir, "u.o")], { cwd: dir, tail: 30 });
  if (!cu.ok) return { status: "build_error", detail: cu.output, errorClass: errorClass(cu.output, new Set([c.function])) };
  const cd = await run(["cc", "-c", "-w", "-fPIC", join(dir, "data.c"), "-o", join(dir, "data.o")], { cwd: dir, tail: 30 });
  if (!cd.ok) return { status: "skipped", detail: `the data does not build:\n${cd.output}` };
  const r = await runProgram(c, dir, [join(dir, "u.o"), join(dir, "data.o")], objcopy);
  if (r.status === "pass") rmSync(dir, { recursive: true, force: true });
  return r;
}
