// DecBench (huggingface.co/datasets/noelo-lab/decbench-dataset, BSD-2): real C
// projects (coreutils, bash, openssh, zlib, ...) built by gcc at -O0, -O2 and
// -O2 -fno-inline, with DWARF. This ingests the sample-set, optimized
// (O2-noinline) and unoptimized (O0) configs' x86-64 ELF functions.
//
//   bun theseus/ingest/decbench.ts [--no-refs]
//
// Per function: the shipped binary is the unstripped copy, a stripped copy is
// the case's binary, the address and translation unit come from DWARF, and the
// source is cut from the dataset's preprocessed sources/<project>/<tu>.c, with the
// declarations it uses as context. The dataset's own results/{ida,ghidra} files
// (IDA 9.2, Ghidra 12.1) could be cut per function at their `// Function: <name> @
// <addr>` headers, but they decompile the unstripped binaries (DWARF names and
// types), so references() runs IDA 9.5 and Ghidra 12.1 on the stripped copies
// instead. The same function linked into several binaries of a project (gnulib in
// coreutils, libssh in openssh) is kept once.

import { existsSync, mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, datasetDir, functionSymbols, pool, type RefJob, references, strip, writeManifest } from "./common.ts";

const DATASET = "decbench";
const HF = "https://huggingface.co/datasets/noelo-lab/decbench-dataset/resolve/main";
const CONFIGS = ["sample-set", "optimized", "unoptimized"];
/** The theZoo malware the dataset ships (its README's list): never ingested. */
const MALWARE = new Set(["mirai", "mydoom", "dexter", "x0r-usb", "minipig"]);

const DIR = datasetDir(DATASET);
const RAW = join(DIR, "raw");
const BIN = join(DIR, "bin");
const UNSTRIPPED = join(DIR, "unstripped");
for (const d of [RAW, BIN, UNSTRIPPED]) mkdirSync(d, { recursive: true });

async function download(path: string, to: string): Promise<boolean> {
  if (existsSync(to)) return true;
  mkdirSync(join(to, ".."), { recursive: true });
  const r = await run(["curl", "-sgfL", "--retry", "4", "--retry-delay", "3", "-o", `${to}.part`, `${HF}/${path}`], { cwd: RAW });
  if (!r.ok) return false;
  renameSync(`${to}.part`, to);
  return true;
}

// ---- C sources ---------------------------------------------------------------


const KEYWORDS = new Set(
  ("auto break case char const continue default do double else enum extern float for goto if inline int long register restrict return short signed sizeof static struct switch typedef union unsigned void volatile while " +
    "_Bool _Complex _Alignas _Alignof _Atomic _Generic _Noreturn _Static_assert _Thread_local __attribute__ __attribute __asm__ __asm asm __inline __inline__ __restrict __restrict__ __extension__ __typeof__ __typeof typeof __const __volatile__ __signed__ __builtin_va_list __int128 __label__")
    .split(" "),
);
const SKIP_GROUP = new Set(["__attribute__", "__attribute", "__declspec", "__asm__", "__asm", "asm", "__typeof__", "__typeof", "typeof", "__alignof__", "_Alignas"]);

/** `src` with comments, string and character literals, and preprocessor lines blanked (same length, newlines kept). */
function mask(src: string): string {
  const out = src.split("");
  let i = 0;
  let lineStart = true;
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (out[k] !== "\n") out[k] = " ";
  };
  while (i < src.length) {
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
    if (c === "/" && src[i + 1] === "*") {
      const j = src.indexOf("*/", i + 2);
      const end = j < 0 ? src.length : j + 2;
      blank(i, end);
      i = end;
    } else if (c === "/" && src[i + 1] === "/") {
      let j = src.indexOf("\n", i);
      if (j < 0) j = src.length;
      blank(i, j);
      i = j;
    } else if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < src.length && src[j] !== c && src[j] !== "\n") j += src[j] === "\\" ? 2 : 1;
      blank(i + 1, j);
      i = j + 1;
    } else i++;
  }
  return out.join("");
}

interface Item {
  start: number;
  end: number;
  /** Set for a function definition: its name and the offset of its body's `{`. */
  fn?: string;
  body?: number;
}

/** The name a function definition's declarator gives, from the masked text before its body. */
function declaratorName(m: string): string | undefined {
  const re = /[A-Za-z_]\w*|\(|\)/g;
  let t: RegExpExecArray | null;
  let prev: string | undefined;
  while ((t = re.exec(m))) {
    if (t[0] === "(") {
      if (prev && SKIP_GROUP.has(prev)) {
        let depth = 1;
        let k = re.lastIndex;
        for (; k < m.length && depth; k++) depth += m[k] === "(" ? 1 : m[k] === ")" ? -1 : 0;
        re.lastIndex = k;
        prev = undefined;
        continue;
      }
      return prev && !KEYWORDS.has(prev) ? prev : undefined;
    }
    prev = t[0] === ")" ? undefined : t[0];
  }
  return undefined;
}

/** The top-level items of a C file: declarations end at `;`, function definitions at their body's `}`. */
function items(src: string, m = mask(src)): Item[] {
  const out: Item[] = [];
  let braces = 0;
  let parens = 0;
  let start = 0;
  let fnBody = -1;
  for (let i = 0; i < m.length; i++) {
    const c = m[i];
    if (c === "(") parens++;
    else if (c === ")") parens = Math.max(0, parens - 1);
    else if (c === "{") {
      if (braces === 0 && parens === 0) {
        if (/\)\s*$/.test(m.slice(start, i))) fnBody = i;
        else if (!m.slice(start, i).trim()) {
          // An old-style definition: `f (a, b) int a; char *b; {` reached `{` as declaration items.
          for (let k = out.length - 1; k >= Math.max(0, out.length - 16) && !out[k]!.fn; k--) {
            if (/\(\s*[A-Za-z_]\w*(?:\s*,\s*[A-Za-z_]\w*)*\s*\)[^;(){}=]*;\s*$/.test(m.slice(out[k]!.start, out[k]!.end))) {
              start = out[k]!.start;
              out.length = k;
              fnBody = i;
              break;
            }
          }
        }
      }
      braces++;
    } else if (c === "}") {
      braces = Math.max(0, braces - 1);
      if (braces === 0 && fnBody >= 0) {
        out.push({ start, end: i + 1, fn: declaratorName(m.slice(start, fnBody)), body: fnBody });
        start = i + 1;
        fnBody = -1;
      }
    } else if (c === ";" && braces === 0 && parens === 0) {
      out.push({ start, end: i + 1 });
      start = i + 1;
    }
  }
  return out;
}

const IDENT = /[A-Za-z_]\w*/g;

function identifiers(m: string): Set<string> {
  const out = new Set<string>();
  for (const t of m.matchAll(IDENT)) if (!KEYWORDS.has(t[0])) out.add(t[0]);
  return out;
}

/** The names a declaration item introduces: tags, enumerators, typedef names, variables and prototypes. */
function declared(m: string): Set<string> {
  const out = new Set<string>();
  for (const t of m.matchAll(/\b(?:struct|union|enum)\s+([A-Za-z_]\w*)\s*\{/g)) out.add(t[1]!);
  for (const t of m.matchAll(/\benum\b[^{;]*\{([^}]*)\}/g)) for (const e of t[1]!.split(",")) {
    const id = e.match(/^\s*([A-Za-z_]\w*)/);
    if (id) out.add(id[1]!);
  }
  for (const t of m.matchAll(/\(\s*\*\s*([A-Za-z_]\w*)\s*\)/g)) out.add(t[1]!);
  let braces = 0;
  let parens = 0;
  for (let i = 0; i < m.length; i++) {
    const c = m[i];
    if (c === "{") braces++;
    else if (c === "}") braces--;
    else if (c === "(") parens++;
    else if (c === ")") parens--;
    else if (braces === 0 && parens === 0 && /[A-Za-z_]/.test(c!) && (i === 0 || !/\w/.test(m[i - 1]!))) {
      const id = m.slice(i).match(/^[A-Za-z_]\w*/)![0];
      const next = m.slice(i + id.length).match(/^\s*(.)/)?.[1];
      if (!KEYWORDS.has(id) && next && ";=,[(".includes(next)) out.add(id);
      i += id.length - 1;
    }
  }
  return out;
}

interface Extracted {
  source: string;
  context: string;
  /** 1-based line of the definition in the file. */
  line: number;
}

const tidy = (s: string) => s.replace(/[ \t]+\n/g, "\n").replace(/\n{3,}/g, "\n\n").trim();

interface ParsedC {
  src: string;
  m: string;
  all: Item[];
  /** Name -> the items that declare or define it. */
  defs: Map<string, number[]>;
}

function parseC(src: string): ParsedC {
  const m = mask(src);
  const all = items(src, m);
  const defs = new Map<string, number[]>();
  all.forEach((it, k) => {
    for (const n of it.fn ? [it.fn] : declared(m.slice(it.start, it.end))) {
      const ks = defs.get(n);
      if (ks) ks.push(k);
      else defs.set(n, [k]);
    }
  });
  return { src, m, all, defs };
}

/**
 * The definition of `name` and the declarations it uses: the types, globals and
 * prototypes its identifiers name, followed transitively, nearest first, in file
 * order, up to `budget` characters. Large initializers are cut to `= { ... }`.
 */
function extractFunction({ src, m, all, defs }: ParsedC, name: string, budget = 8_000): Extracted[] {
  const text = (k: number): string => {
    const it = all[k]!;
    if (it.fn) return tidy(src.slice(it.start, it.body)) + ";";
    let t = tidy(src.slice(it.start, it.end));
    const eq = m.slice(it.start, it.end).search(/=\s*\{/);
    if (t.length > 2000 && eq >= 0) t = tidy(src.slice(it.start, it.start + eq)) + " = { /* ... */ };";
    return t;
  };
  const uses = (k: number): Set<string> => {
    const it = all[k]!;
    return identifiers(m.slice(it.start, it.fn ? it.body : it.end));
  };
  return (defs.get(name) ?? []).flatMap((self) => {
    const it = all[self]!;
    if (it.fn !== name) return [];
    const picked = new Set<number>();
    let size = 0;
    let frontier = identifiers(m.slice(it.start, it.end));
    const seen = new Set<string>([name]);
    let full = false;
    while (frontier.size && !full) {
      const level: number[] = [];
      for (const id of frontier) {
        if (seen.has(id)) continue;
        seen.add(id);
        const ks = (defs.get(id) ?? []).filter((k) => k !== self);
        const decls = ks.filter((k) => !all[k]!.fn);
        for (const k of decls.length ? decls : ks) if (!picked.has(k) && !level.includes(k)) level.push(k);
      }
      for (const k of level.sort((a, b) => a - b)) {
        const cost = text(k).length + 1;
        if (size + cost > budget) {
          full = true;
          break;
        }
        picked.add(k);
        size += cost;
      }
      frontier = new Set(level.filter((k) => picked.has(k)).flatMap((k) => [...uses(k)]));
    }
    const context = [...picked].sort((a, b) => a - b).map(text);
    const line = src.slice(0, it.start).split("\n").length + (src.slice(it.start, it.end).match(/^\s*/)![0].split("\n").length - 1);
    return [{ source: tidy(src.slice(it.start, it.end)), context: context.join("\n"), line }];
  });
}

// ---- binaries ----------------------------------------------------------------

interface ManifestBinary {
  project: string;
  opt: string;
  binary: string;
  binary_path: string;
  size: number;
  functions: string[];
}

interface Binary extends ManifestBinary {
  configs: Set<string>;
  sampled: Set<string>;
}

/** The machine an ELF's header names, read with a range request so non-x86-64 builds are never downloaded. */
async function machine(path: string): Promise<string> {
  const r = await fetch(`${HF}/${path}`, { headers: { Range: "bytes=0-19" } });
  if (!r.ok) throw new Error(`cannot read the ELF header of ${path}: HTTP ${r.status}`);
  const b = new Uint8Array(await r.arrayBuffer());
  if (b[0] === 0x4d && b[1] === 0x5a) return "pe";
  if (!(b[0] === 0x7f && b[1] === 0x45 && b[2] === 0x4c && b[3] === 0x46)) return "unknown";
  const em = b[18]! | (b[19]! << 8);
  return { 0x3e: "x86-64", 0x03: "x86", 0x28: "arm", 0xb7: "aarch64" }[em] ?? `elf-${em}`;
}

interface Sub {
  name: string;
  cu: string;
  entry: number;
  end: number;
  declLine?: number;
}

/** Every function with code in the DWARF, and the first compile unit's producer. */
async function dwarf(binary: string): Promise<{ subs: Sub[]; producer: string }> {
  const r = await run(["llvm-dwarfdump", "--debug-info", "--recurse-depth=1", binary], { cwd: RAW, tail: 50_000_000 });
  const subs: Sub[] = [];
  const decl = new Map<number, { name?: string; line?: number }>();
  const concrete: { origin?: number; name?: string; cu: string; entry: number; end: number; line?: number }[] = [];
  let cu = "";
  let producer = "";
  let die: { off: number; tag: string; depth: number; at: Map<string, string>; ranges: [number, number][] } | undefined;
  const ref = (v: string | undefined) => v?.match(/^\(0x([0-9a-f]+)(?: "(.*)")?\)/);
  const str = (v: string | undefined) => v?.match(/^\("(.*)"\)/)?.[1];
  const num = (v: string | undefined) => (v ? Number(v.match(/^\((0x[0-9a-f]+|\d+)/)?.[1] ?? NaN) : NaN);
  const finish = () => {
    if (!die) return;
    const { at } = die;
    if (die.tag === "DW_TAG_compile_unit") {
      cu = str(at.get("DW_AT_name")) ?? "";
      producer ||= str(at.get("DW_AT_producer")) ?? "";
    } else if (die.tag === "DW_TAG_subprogram" && die.depth === 1) {
      const origin = ref(at.get("DW_AT_abstract_origin")) ?? ref(at.get("DW_AT_specification"));
      const name = str(at.get("DW_AT_name")) ?? origin?.[2];
      const line = num(at.get("DW_AT_decl_line"));
      decl.set(die.off, { name, line: Number.isNaN(line) ? undefined : line });
      const entry = die.ranges[0]?.[0] ?? num(at.get("DW_AT_low_pc"));
      const end = die.ranges[0]?.[1] ?? num(at.get("DW_AT_high_pc"));
      if (entry > 0 && end > entry)
        concrete.push({ origin: origin ? parseInt(origin[1]!, 16) : undefined, name, cu, entry, end, line: Number.isNaN(line) ? undefined : line });
    }
    die = undefined;
  };
  let lastAttr = "";
  for (const line of r.output.split("\n")) {
    const h = line.match(/^0x([0-9a-f]+):( +)(DW_TAG_\w+|NULL)/);
    if (h) {
      finish();
      die = { off: parseInt(h[1]!, 16), tag: h[3]!, depth: (h[2]!.length - 1) / 2, at: new Map(), ranges: [] };
      continue;
    }
    if (!die) continue;
    const a = line.match(/^\s+(DW_AT_\w+)\s+(\(.*)$/);
    if (a) {
      die.at.set(a[1]!, a[2]!);
      lastAttr = a[1]!;
      const rg = a[2]!.match(/\[0x([0-9a-f]+), 0x([0-9a-f]+)\)/);
      if (lastAttr === "DW_AT_ranges" && rg) die.ranges.push([parseInt(rg[1]!, 16), parseInt(rg[2]!, 16)]);
      continue;
    }
    const rg = line.match(/^\s+\[0x([0-9a-f]+), 0x([0-9a-f]+)\)/);
    if (rg && lastAttr === "DW_AT_ranges") die.ranges.push([parseInt(rg[1]!, 16), parseInt(rg[2]!, 16)]);
  }
  finish();
  for (const c of concrete) {
    const o = c.origin !== undefined ? decl.get(c.origin) : undefined;
    const name = c.name ?? o?.name;
    if (name) subs.push({ name, cu: c.cu, entry: c.entry, end: c.end, declLine: c.line ?? o?.line });
  }
  return { subs, producer };
}

interface Code {
  imports: Set<string>;
  indirectJump: boolean;
}

/** Per function entry: the imported functions it calls or jumps to, and whether it has an indirect jump (a jump table). */
async function disassembly(binary: string): Promise<Map<number, Code>> {
  const r = await run(["objdump", "-d", "--no-show-raw-insn", binary], { cwd: RAW, tail: 50_000_000 });
  const out = new Map<number, Code>();
  let cur: Code | undefined;
  for (const line of r.output.split("\n")) {
    const h = line.match(/^([0-9a-f]+) <.*>:$/);
    if (h) {
      cur = { imports: new Set(), indirectJump: false };
      out.set(parseInt(h[1]!, 16), cur);
      continue;
    }
    if (!cur) continue;
    const insn = line.match(/^\s+[0-9a-f]+:\s+(?:bnd |notrack )*(call|jmp)\s+(.*)$/);
    if (!insn) continue;
    const target = insn[2]!.match(/<([^@+>]+)@(?:plt|GLIBC[^>]*|Base)>/);
    if (target) cur.imports.add(target[1]!);
    else if (insn[1] === "jmp" && insn[2]!.startsWith("*") && !insn[2]!.includes("(%rip)")) cur.indirectJump = true;
  }
  return out;
}

async function glibcImports(binary: string): Promise<Set<string>> {
  const r = await run(["nm", "-D", "--undefined-only", binary], { cwd: RAW, tail: 1_000_000 });
  return new Set([...r.output.matchAll(/^\s*U (\S+)@GLIBC_/gm)].map((m) => m[1]!));
}

/**
 * references() with IDA in one call over every binary and Ghidra split into `ghidraRuns`
 * headless runs at once (one JVM analyzes its programs one after another), balanced by
 * binary size and function count. Logs how long each took.
 */
async function allReferences(jobs: RefJob[], ghidraRuns: number, idaParallel: number): Promise<Map<string, { ida?: string; ghidra?: string }>> {
  const weight = (j: RefJob) => statSync(j.binary).size + 50_000 * j.addresses.length;
  const groups = Array.from({ length: ghidraRuns }, () => ({ weight: 0, jobs: [] as RefJob[] }));
  for (const j of [...jobs].sort((a, c) => weight(c) - weight(a))) {
    const g = groups.reduce((a, c) => (c.weight < a.weight ? c : a));
    g.jobs.push(j);
    g.weight += weight(j);
  }
  const timed = async (what: string, n: number, p: Promise<Map<string, { ida?: string; ghidra?: string }>>) => {
    const t0 = Date.now();
    const r = await p;
    console.log(`${what}: ${n} binaries in ${((Date.now() - t0) / 60_000).toFixed(1)} min`);
    return r;
  };
  const results = await Promise.all([
    timed("IDA", jobs.length, references(DATASET, jobs, { ghidra: false, idaParallel })),
    ...groups.filter((g) => g.jobs.length).map((g, k) => timed(`Ghidra run ${k + 1}`, g.jobs.length, references(DATASET, g.jobs, { ida: false }))),
  ]);
  const out = new Map<string, { ida?: string; ghidra?: string }>();
  for (const r of results) for (const [binary, refs] of r) out.set(binary, { ...out.get(binary), ...refs });
  return out;
}

// ---- main --------------------------------------------------------------------

const skipped = new Map<string, number>();
const examples = new Map<string, string[]>();
const skip = (reason: string, n = 1, example?: string) => {
  skipped.set(reason, (skipped.get(reason) ?? 0) + n);
  const ex = examples.get(reason) ?? [];
  if (example && ex.length < 3) examples.set(reason, [...ex, example]);
};

const sources = new Map<string, string[]>();
const binaries = new Map<string, Binary>();
for (const config of CONFIGS) {
  const path = join(RAW, "configs", config, "manifest.json");
  if (!(await download(`configs/${config}/manifest.json`, path))) throw new Error(`cannot download the ${config} manifest`);
  const m = JSON.parse(readFileSync(path, "utf8")) as { projects: Record<string, { sources: string[] }>; binaries: ManifestBinary[] };
  for (const [p, { sources: s }] of Object.entries(m.projects)) sources.set(p, [...new Set([...(sources.get(p) ?? []), ...s])]);
  for (const b of m.binaries) {
    const have = binaries.get(b.binary_path) ?? { ...b, functions: [], configs: new Set(), sampled: new Set() };
    have.functions = [...new Set([...have.functions, ...b.functions])];
    have.configs.add(config);
    if (config === "sample-set") for (const f of b.functions) have.sampled.add(f);
    binaries.set(b.binary_path, have);
  }
}
console.log(`${binaries.size} binaries, ${[...binaries.values()].reduce((n, b) => n + b.functions.length, 0)} functions in ${CONFIGS.join(", ")}`);

const headersPath = join(RAW, "machines.json");
const machines: Record<string, string> = existsSync(headersPath) ? JSON.parse(readFileSync(headersPath, "utf8")) : {};
const candidates = [...binaries.values()].filter((b) => {
  if (!MALWARE.has(b.project)) return true;
  skip("malware project (theZoo)", b.functions.length);
  return false;
});
await pool(candidates.filter((b) => !machines[b.binary_path]), 16, async (b) => {
  machines[b.binary_path] = await machine(b.binary_path);
});
writeFileSync(headersPath, JSON.stringify(machines, null, 1));
const x86 = candidates.filter((b) => {
  if (machines[b.binary_path] === "x86-64") return true;
  skip(`not x86-64 ELF (${machines[b.binary_path]})`, b.functions.length);
  return false;
});
console.log(`${x86.length} x86-64 ELF binaries`);

/** "O2-noinline__bash__bash": unique within the dataset, file-name safe (coreutils' `[` becomes `_5b`). */
const nameOf = (b: Binary) => `${b.opt}__${b.project}__${basename(b.binary_path)}`.replace(/[^\w.+-]/g, (c) => `_${c.charCodeAt(0).toString(16)}`);

interface Found {
  b: Binary;
  fn: string;
  sub: Sub;
  address: string;
  producer: string;
  code?: Code;
  glibc: Set<string>;
}

const found: Found[] = [];
await pool(x86, 6, async (b) => {
  const unstripped = join(UNSTRIPPED, nameOf(b));
  const stripped = join(BIN, nameOf(b));
  if (!(await download(b.binary_path, unstripped))) return skip("binary download failed", b.functions.length);
  if (!existsSync(stripped) && !(await strip(unstripped, stripped))) return skip("strip failed", b.functions.length);
  const [{ subs, producer }, symbols, code, glibc] = await Promise.all([dwarf(unstripped), functionSymbols(unstripped), disassembly(unstripped), glibcImports(unstripped)]);
  const symbolAt = new Map([...symbols].map(([name, addr]) => [parseInt(addr, 16), { name, addr }]));
  for (const fn of b.functions) {
    // DWARF names a gcc clone (fn.isra.0, fn.constprop.0) after its origin: prefer the
    // entry whose symbol is `fn` itself. Of two static functions named `fn` (in two units),
    // functionSymbols keeps one, and that one is the case: its unit gives its source.
    const named = subs.filter((s) => s.name === fn);
    const exact = named.filter((s) => symbolAt.get(s.entry)?.name === fn);
    const pick = exact.length ? exact : named;
    const entries = new Set(pick.map((s) => s.entry));
    const where = `${b.binary_path} ${fn}`;
    if (!named.length) skip("no DWARF function with code", 1, where);
    else if (entries.size > 1) skip("name defined more than once in the binary", 1, where);
    else if (!symbolAt.has(pick[0]!.entry)) skip("DWARF entry is not a function symbol", 1, where);
    else found.push({ b, fn, sub: pick[0]!, address: symbolAt.get(pick[0]!.entry)!.addr, producer, code: code.get(pick[0]!.entry), glibc });
  }
});
console.log(`${found.length} functions located`);

// The same function in several binaries of a project: keep the sampled one, else the one in the smallest binary.
const unique = new Map<string, Found>();
const rank = (f: Found) => [f.b.sampled.has(f.fn) ? 0 : 1, f.b.size, f.b.binary_path] as const;
for (const f of found) {
  const key = `${f.b.opt}|${f.b.project}|${basename(f.sub.cu)}|${f.fn}`;
  const have = unique.get(key);
  if (!have) unique.set(key, f);
  else {
    const [a, c] = [rank(f), rank(have)];
    if (a[0] < c[0] || (a[0] === c[0] && (a[1] < c[1] || (a[1] === c[1] && a[2] < c[2])))) unique.set(key, f);
    skip("duplicate of the same function in another binary");
  }
}

/**
 * sources/<project>/<file> for a compile unit: <stem>.c and the binary's own automake
 * per-target <binary>-<stem>.c (`own`), other targets' <target>-<stem>.c (`other`), each
 * with its content variants <name>.<hash>.c.
 */
function sourceFiles(project: string, cu: string, binary: string): { own: string[]; other: string[] } {
  const stem = basename(cu).replace(/\.[^.]+$/, "");
  const base = (p: string) => basename(p).replace(/\.c$/, "").replace(/\.[0-9a-f]{8}$/, "");
  const files = (sources.get(project) ?? []).filter((p) => base(p) === stem || base(p).endsWith(`-${stem}`));
  const own = files.filter((p) => base(p) === stem || base(p) === `${binary}-${stem}`);
  return { own, other: files.filter((p) => !own.includes(p)) };
}
const allSourceFiles = (f: Found) => {
  const { own, other } = sourceFiles(f.b.project, f.sub.cu, basename(f.b.binary_path));
  return [...own, ...other];
};

const needed = [...new Set([...unique.values()].flatMap(allSourceFiles))];
await pool(needed, 8, async (p) => {
  await download(p, join(RAW, p));
});
console.log(`${needed.length} source files`);

const parsed = new Map<string, ParsedC | undefined>();
const parse = (p: string) => {
  if (!parsed.has(p)) parsed.set(p, existsSync(join(RAW, p)) ? parseC(readFileSync(join(RAW, p), "utf8")) : undefined);
  return parsed.get(p);
};

const cases: CorpusCase[] = [];
const binarySet = new Map<string, string[]>();
for (const f of unique.values()) {
  // The definition in the unit's own file, else in another target's file of that name;
  // among content variants, the one whose definition sits closest to DWARF's declaration line.
  const { own, other } = sourceFiles(f.b.project, f.sub.cu, basename(f.b.binary_path));
  const definitions = (paths: string[]) =>
    paths.flatMap((p) => {
      const file = parse(p);
      return file ? extractFunction(file, f.fn) : [];
    });
  let options = definitions(own);
  if (!options.length) options = definitions(other);
  if (!options.length) {
    const where = `${f.b.binary_path} ${f.fn} (${basename(f.sub.cu)})`;
    skip(own.length + other.length ? "definition not found in its source file" : "no source file for its compile unit", 1, where);
    continue;
  }
  options.sort((a, c) => Math.abs(a.line - (f.sub.declLine ?? 0)) - Math.abs(c.line - (f.sub.declLine ?? 0)));
  const { source, context } = options[0]!;
  const body = mask(source);
  const size = f.sub.end - f.sub.entry;
  const compiler = f.producer.startsWith("GNU") ? "gcc" : /clang/i.test(f.producer) ? "clang" : "unknown";
  const version = f.producer.match(/\b(\d+\.\d+(?:\.\d+)?)\b/)?.[1];
  const opt = f.b.opt.split("-")[0]!;
  const imports = f.code?.imports ?? new Set<string>();
  const stripped = join(BIN, nameOf(f.b));
  const features: Record<string, boolean> = {
    dataset_decbench: true,
    lang_c: true,
    [`compiler_${compiler}`]: true,
    [`opt_${opt}`]: true,
    [`project_${f.b.project.replace(/\W/g, "_")}`]: true,
    has_loop: /\b(for|while|do)\b/.test(body),
    has_switch: /\bswitch\b/.test(body),
    has_goto: /\bgoto\b/.test(body),
    recursive: new RegExp(`\\b${f.fn}\\s*\\(`).test(body.slice(body.indexOf("{"))),
    calls_libc: [...imports].some((n) => f.glibc.has(n)),
    calls_import: imports.size > 0,
    has_jump_table: f.code?.indirectJump ?? false,
    size_small: size < 128,
    size_medium: size >= 128 && size < 1024,
    size_large: size >= 1024,
  };
  if (f.b.opt === "O2-noinline") features.fno_inline = true;
  for (const c of f.b.configs) if (c !== "sample-set" || f.b.sampled.has(f.fn)) features[`config_${c.replace(/-/g, "_")}`] = true;
  cases.push({
    id: `${DATASET}/${f.b.opt}/${f.b.project}/${basename(f.b.binary_path)}/${f.fn}`,
    dataset: DATASET,
    binary: stripped,
    address: f.address,
    function: f.fn,
    unstripped: join(UNSTRIPPED, nameOf(f.b)),
    language: "c",
    compiler: version ? `${compiler} ${version}` : compiler,
    opt: f.b.opt,
    size,
    source,
    context: context || undefined,
    features,
  });
  binarySet.set(stripped, [...(binarySet.get(stripped) ?? []), f.address]);
}
cases.sort((a, c) => a.id.localeCompare(c.id));

const withRefs = async () => {
  const refs = await allReferences([...binarySet].map(([binary, addresses]) => ({ binary, addresses })), 6, 6);
  for (const c of cases) {
    const r = refs.get(c.binary);
    if (r?.ida || r?.ghidra) c.refs = r;
  }
};
if (process.argv.includes("--no-refs")) {
  for (const c of cases) {
    const base = join(DIR, "refs", basename(c.binary));
    const ida = existsSync(`${base}.ida.json`) ? `${base}.ida.json` : undefined;
    const ghidra = existsSync(`${base}.ghidra.json`) ? `${base}.ghidra.json` : undefined;
    if (ida || ghidra) c.refs = { ida, ghidra };
  }
  writeManifest(DATASET, cases);
} else {
  writeManifest(DATASET, cases);
  await withRefs();
  writeManifest(DATASET, cases);
}

const count = (f: (c: CorpusCase) => string) => Object.fromEntries([...cases.reduce((m, c) => m.set(f(c), (m.get(f(c)) ?? 0) + 1), new Map<string, number>())].sort());
console.log(JSON.stringify({ cases: cases.length, byOpt: count((c) => c.opt!), sampleSet: cases.filter((c) => c.features.config_sample_set).length, skipped: Object.fromEntries(skipped), examples: Object.fromEntries(examples) }, null, 1));
console.log(`manifest: ${join(DIR, "manifest.jsonl")}`);
