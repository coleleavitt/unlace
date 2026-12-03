// A sample of Assemblage's Rust dataset (huggingface.co/datasets/changliu8541/assemblage-rust):
// permissively licensed GitHub crates built by rustc nightly-2026-06-15 for
// x86_64-unknown-linux-gnu, with per-function metadata (address ranges, source
// file and lines).
//
//   bun theseus/ingest/assemblage_rust.ts [--no-refs]
//
// BUILDS was picked once from index.jsonl, index_members.parquet and the metadata of
// about 250 candidate builds: llvm builds at O2/O3 in RelWithDebInfo (the mode whose
// metadata maps repository functions to source lines) of 15 permissively licensed
// repositories with the most out-of-line repository functions of 32 bytes or more,
// plus six gcc-backend builds of the same repositories (rustc_codegen_gcc metadata
// maps few functions to lines, so those give fewer cases). Only each build's
// binaries and metadata are fetched, by range requests into the repository tar, then
// the repository's source archive.
//
// Per binary: up to PER_BINARY repository functions of MIN_SIZE bytes or more whose
// `fn` item can be cut from the source, closures only when too few others remain.
// Derived trait impls and drop glue are skipped. The address is the metadata's
// rva_start, checked against the unstripped binary's symbol table.
import { existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, datasetDir, functionSymbols, pool, type RefJob, references, strip, writeManifest } from "./common.ts";

const DATASET = "assemblage_rust";
const HF = "https://huggingface.co/datasets/changliu8541/assemblage-rust/resolve/main";
const PER_BINARY = 40;
const MIN_SIZE = 32;

/** [build directory, repository tar]. */
const BUILDS: [string, string][] = [
  ["AarambhDevHub_toy-lang_4173f5beb172-O2-llvm-RelWithDebInfo", "repos/AarambhDevHub__toy-lang.tar"],
  ["hexerei_AoC-2025_69239f429648-O3-llvm-RelWithDebInfo", "repos/hexerei__AoC-2025.tar"],
  ["jakesarjeant_derive_parser_5f7bc9c9820c-O2-llvm-RelWithDebInfo", "repos/jakesarjeant__derive_parser.tar"],
  ["JohnDeeZimmermann_maple_9143ada9aeea-O2-llvm-RelWithDebInfo", "repos/JohnDeeZimmermann__maple.tar"],
  ["jvm_git-dash_cc66d321f426-O2-llvm-RelWithDebInfo", "repos/jvm__git-dash.tar"],
  ["kcirtapfromspace_sudoku-core_ad8f024d507a-O2-gcc-RelWithDebInfo", "repos/kcirtapfromspace__sudoku-core.tar"],
  ["kcirtapfromspace_sudoku-core_ad8f024d507a-O2-llvm-RelWithDebInfo", "repos/kcirtapfromspace__sudoku-core.tar"],
  ["kiroushi_gr2-rs_ecd916ed58a6-O2-llvm-RelWithDebInfo", "repos/kiroushi__gr2-rs.tar"],
  ["m-ali-akbay_datastore_8860ac7919e6-O2-llvm-RelWithDebInfo", "repos/m-ali-akbay__datastore.tar"],
  ["MalekkJam_rs-bp_6fe1027b73e8-O2-llvm-RelWithDebInfo", "repos/MalekkJam__rs-bp.tar"],
  ["NathanRoyer_rush_3e379eac1c19-O2-gcc-RelWithDebInfo", "repos2/NathanRoyer__rush.tar"],
  ["NathanRoyer_rush_3e379eac1c19-O3-llvm-RelWithDebInfo", "repos2/NathanRoyer__rush.tar"],
  ["sile_siru_98b6e4902f00-O2-gcc-RelWithDebInfo", "repos/sile__siru.tar"],
  ["sile_siru_98b6e4902f00-O2-llvm-RelWithDebInfo", "repos/sile__siru.tar"],
  ["simbo1905_jtd-wasm_caa591c922dd-O2-llvm-RelWithDebInfo", "repos/simbo1905__jtd-wasm.tar"],
  ["simbo1905_jtd-wasm_caa591c922dd-O3-gcc-RelWithDebInfo", "repos/simbo1905__jtd-wasm.tar"],
  ["That-H_bandit_lite_a33777267b64-O3-llvm-RelWithDebInfo", "repos/That-H__bandit_lite.tar"],
  ["thuupx_uvie-rs_4d4ba4988e6e-O2-gcc-RelWithDebInfo", "repos/thuupx__uvie-rs.tar"],
  ["thuupx_uvie-rs_4d4ba4988e6e-O3-llvm-RelWithDebInfo", "repos/thuupx__uvie-rs.tar"],
  ["ttlg_AGICompiler_60e9024e6bc0-O2-gcc-RelWithDebInfo", "repos/ttlg__AGICompiler.tar"],
  ["ttlg_AGICompiler_60e9024e6bc0-O3-llvm-RelWithDebInfo", "repos/ttlg__AGICompiler.tar"],
];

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

async function range(path: string, start: number, length: number): Promise<Uint8Array> {
  for (let attempt = 0; ; attempt++) {
    const r = await fetch(`${HF}/${path}`, { headers: { Range: `bytes=${start}-${start + length - 1}` } });
    if (r.status === 206) return new Uint8Array(await r.arrayBuffer());
    if (attempt >= 3) throw new Error(`${path} bytes ${start}+${length}: HTTP ${r.status}`);
    await Bun.sleep(2000 * (attempt + 1));
  }
}

/** The members of a remote tar under `prefix`: name -> [data offset, size], read header by header. */
async function tarMembers(tar: string, prefix: string): Promise<Map<string, [number, number]>> {
  const out = new Map<string, [number, number]>();
  const text = (b: Uint8Array, a: number, n: number) => new TextDecoder().decode(b.subarray(a, a + n)).replace(/\0.*$/s, "");
  let off = 0;
  let longName: string | undefined;
  let seen = false;
  for (;;) {
    const h = await range(tar, off, 512);
    if (h.length < 512 || h.every((x) => x === 0)) break;
    const size = parseInt(text(h, 124, 12).trim() || "0", 8);
    const type = String.fromCharCode(h[156]!);
    const data = off + 512;
    off = data + Math.ceil(size / 512) * 512;
    if (type === "L") {
      longName = text(await range(tar, data, size), 0, size);
      continue;
    }
    const ustarPrefix = text(h, 0, 0) || (text(h, 257, 5) === "ustar" ? text(h, 345, 155) : "");
    const name = longName ?? (ustarPrefix ? `${ustarPrefix}/${text(h, 0, 100)}` : text(h, 0, 100));
    longName = undefined;
    if (name.startsWith(prefix)) {
      seen = true;
      out.set(name.slice(prefix.length), [data, size]);
    } else if (seen) break;
  }
  return out;
}

// ---- Rust sources ------------------------------------------------------------

/** `src` with comments, strings and char literals blanked (same length, newlines kept). */
function maskRust(src: string): string {
  const out = src.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (out[k] !== "\n") out[k] = " ";
  };
  let i = 0;
  while (i < src.length) {
    const c = src[i]!;
    if (c === "/" && src[i + 1] === "/") {
      let j = src.indexOf("\n", i);
      if (j < 0) j = src.length;
      blank(i, j);
      i = j;
    } else if (c === "/" && src[i + 1] === "*") {
      let depth = 1;
      let j = i + 2;
      while (j < src.length && depth) {
        if (src[j] === "/" && src[j + 1] === "*") (depth++, (j += 2));
        else if (src[j] === "*" && src[j + 1] === "/") (depth--, (j += 2));
        else j++;
      }
      blank(i, j);
      i = j;
    } else if ((c === "r" || (c === "b" && src[i + 1] === "r")) && /^b?r#*"/.test(src.slice(i, i + 260)) && !/\w/.test(src[i - 1] ?? "")) {
      const m = src.slice(i).match(/^b?r(#*)"/)!;
      const close = `"${m[1]}`;
      const j = src.indexOf(close, i + m[0].length);
      const end = j < 0 ? src.length : j + close.length;
      blank(i + m[0].length, end - close.length);
      i = end;
    } else if (c === '"') {
      let j = i + 1;
      while (j < src.length && src[j] !== '"') j += src[j] === "\\" ? 2 : 1;
      blank(i + 1, j);
      i = j + 1;
    } else if (c === "'") {
      // A char literal ('x', '\n', '\u{1F600}'), else a lifetime or label.
      const m = src.slice(i, i + 12).match(/^'(?:\\(?:u\{[0-9a-fA-F]+\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])'/u);
      if (m) {
        blank(i + 1, i + m[0].length - 1);
        i += m[0].length;
      } else i++;
    } else i++;
  }
  return out.join("");
}

interface FnItem {
  name: string;
  start: number;
  end: number;
  firstLine: number;
  lastLine: number;
}

interface RustFile {
  src: string;
  m: string;
  fns: FnItem[];
  lineStarts: number[];
}

function parseRust(src: string): RustFile {
  const m = maskRust(src);
  const lineStarts = [0];
  for (let k = 0; k < src.length; k++) if (src[k] === "\n") lineStarts.push(k + 1);
  const lineOf = (off: number) => {
    let lo = 0;
    let hi = lineStarts.length - 1;
    while (lo < hi) {
      const mid = (lo + hi + 1) >> 1;
      if (lineStarts[mid]! <= off) lo = mid;
      else hi = mid - 1;
    }
    return lo + 1;
  };
  const fns: FnItem[] = [];
  for (const f of m.matchAll(/\bfn\s+(?:r#)?([A-Za-z_]\w*)/g)) {
    // The body: the first `{` outside parentheses and brackets, unless a `;` ends a bodiless declaration first.
    let k = f.index! + f[0].length;
    let depth = 0;
    for (; k < m.length; k++) {
      const c = m[k];
      if (c === "(" || c === "[") depth++;
      else if (c === ")" || c === "]") depth--;
      else if (depth === 0 && (c === "{" || c === ";")) break;
    }
    if (m[k] !== "{") continue;
    let braces = 0;
    let end = k;
    for (; end < m.length; end++) {
      if (m[end] === "{") braces++;
      else if (m[end] === "}" && --braces === 0) break;
    }
    // The item starts at its line, with the attributes and doc comments right above it.
    let start = src.lastIndexOf("\n", f.index!) + 1;
    for (;;) {
      const prevEnd = start - 1;
      if (prevEnd <= 0) break;
      const prevStart = src.lastIndexOf("\n", prevEnd - 1) + 1;
      const line = src.slice(prevStart, prevEnd).trim();
      if (!/^(#\[|#!\[|\/\/\/|\/\/!)/.test(line)) break;
      start = prevStart;
    }
    fns.push({ name: f[1]!, start, end: end + 1, firstLine: lineOf(start), lastLine: lineOf(end) });
  }
  return { src, m, fns, lineStarts };
}

/** The `impl ... {` header enclosing `off`, when there is one. */
function implHeader(file: RustFile, off: number): string | undefined {
  let best: string | undefined;
  for (const im of file.m.matchAll(/(^|\n)[ \t]*(?:unsafe\s+)?impl\b[^{;]*\{/g)) {
    const open = im.index! + im[0].length - 1;
    if (open > off) break;
    let braces = 0;
    let k = open;
    for (; k < file.m.length; k++) {
      if (file.m[k] === "{") braces++;
      else if (file.m[k] === "}" && --braces === 0) break;
    }
    if (k > off) best = file.src.slice(im.index! + im[1]!.length, open + 1).trim().replace(/\s+/g, " ");
  }
  return best;
}

/** The function name a demangled path ends in, without generic arguments, and whether it is a closure. */
function fnName(demangled: string): { name?: string; closure: boolean } {
  let s = demangled;
  const closure = /::\{closure#\d+\}/.test(s);
  s = s.replace(/::\{[^{}]*\}/g, "");
  // Drop generic arguments, innermost first.
  for (let prev = ""; prev !== s; ) {
    prev = s;
    s = s.replace(/::<[^<>]*>/g, "").replace(/<[^<>]*>/g, (g) => (/ as /.test(g) || !g.includes("::") ? "" : g));
  }
  const name = s.split("::").pop()?.replace(/[<>]/g, "").trim();
  return { name: name && /^[A-Za-z_]\w*$/.test(name) ? name : undefined, closure };
}

const GLUE = /drop_in_place|as core::fmt::Debug>::fmt|as core::clone::Clone>::clone|as core::cmp::\w+>::|as core::hash::Hash>::hash|as core::default::Default>::default|as core::marker::|as serde::|::\{shim:|\{vtable/;

// ---- binaries ----------------------------------------------------------------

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

interface MetaFunction {
  function_name: string;
  demangled_name: string;
  origin: string;
  source_file: string;
  function_info: { rva_start: string; rva_end: string }[];
  lines: { line_number: number; source_file: string }[];
}

interface Meta {
  Compiler_version: string;
  Codegen_backend: string;
  Optimization: string;
  Build_mode: string;
  Binary_info_list: { file: string; functions: MetaFunction[] }[];
}

/** Every file under `dir`, relative, skipping .git and target. */
function filesUnder(dir: string, rel = ""): string[] {
  return readdirSync(join(dir, rel), { withFileTypes: true }).flatMap((e) => {
    const p = rel ? `${rel}/${e.name}` : e.name;
    if (e.isDirectory()) return e.name === ".git" || e.name === "target" ? [] : filesUnder(dir, p);
    return e.isFile() ? [p] : [];
  });
}

/** The repository's crate names: Cargo.toml package, lib and target names, and src/bin and examples files. */
function crateNames(dir: string, files: string[]): Set<string> {
  const out = new Set<string>();
  for (const p of files) {
    if (basename(p) === "Cargo.toml") {
      let section = "";
      for (const line of readFileSync(join(dir, p), "utf8").split("\n")) {
        const s = line.match(/^\s*\[\[?([^\]]+)\]/);
        if (s) section = s[1]!.trim();
        const n = line.match(/^\s*name\s*=\s*"([^"]+)"/);
        if (n && ["package", "lib", "bin", "example", "test", "bench"].includes(section)) out.add(n[1]!.replace(/-/g, "_"));
      }
    }
    const target = p.match(/(?:^|\/)(?:src\/bin|examples)\/([^/]+?)(?:\/main)?\.rs$/);
    if (target) out.add(target[1]!.replace(/-/g, "_"));
  }
  return out;
}

/** The crate a demangled path belongs to: its first segment, inside a leading `<`. */
const crateOf = (demangled: string) => demangled.replace(/^<+/, "").match(/^[A-Za-z_]\w*/)?.[0] ?? "";

// A stable shuffle: order by a hash of the name.
const hash = (s: string) => {
  let x = 2166136261;
  for (let k = 0; k < s.length; k++) x = Math.imul(x ^ s.charCodeAt(k), 16777619) >>> 0;
  return x;
};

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

const manifestPath = join(RAW, "sources-manifest.json");
if (!(await download("sources/manifest.json", manifestPath))) throw new Error("cannot download sources/manifest.json");
const sourceArchives = new Map(
  (JSON.parse(readFileSync(manifestPath, "utf8")) as { repos: { file: string; tar: string; license: string }[] }).repos.map((r) => [r.tar, r]),
);

const cases: CorpusCase[] = [];
const jobs = new Map<string, string[]>();
await pool(BUILDS, 4, async ([build, tar]) => {
  const repo = basename(tar, ".tar");
  const flag = build.match(/-(O[0-3sz])-(llvm|gcc|cranelift)-(\w+)$/)!;
  const [opt, backend, mode] = [flag[1]!, flag[2]!, flag[3]!];
  const dir = join(RAW, "builds", build);
  mkdirSync(dir, { recursive: true });

  // The build's binaries and metadata, by range requests into the repository tar.
  let members: Map<string, [number, number]> | undefined;
  /** The member, kept zstd-compressed as it is stored. */
  const fetchMember = async (name: string, to: string) => {
    if (existsSync(to)) return;
    members ??= await tarMembers(tar, `${build}/`);
    const at = members.get(name);
    if (!at) throw new Error(`${tar}: no member ${build}/${name}`);
    writeFileSync(to, await range(tar, at[0], at[1]));
  };
  const unzstd = async (from: string, to: string) => {
    const r = await run(["zstd", "-dq", "-f", from, "-o", to], { cwd: dir });
    if (!r.ok) throw new Error(`zstd ${from}: ${r.output}`);
  };
  const metaZst = join(dir, "assemblage_meta.json.zst");
  await fetchMember("metadata/assemblage_meta.json.zst", metaZst);
  // The metadata is 15-80 MB unpacked: unpack it only to read it.
  await unzstd(metaZst, `${metaZst}.json`);
  const meta = JSON.parse(readFileSync(`${metaZst}.json`, "utf8")) as Meta;
  rmSync(`${metaZst}.json`);

  // The repository's source tree, without .git.
  const srcDir = join(RAW, "src", repo);
  if (!existsSync(srcDir)) {
    const archive = sourceArchives.get(tar);
    if (!archive) throw new Error(`no source archive for ${tar}`);
    const local = join(RAW, basename(archive.file));
    if (!(await download(archive.file, local))) throw new Error(`cannot download ${archive.file}`);
    mkdirSync(`${srcDir}.part`, { recursive: true });
    const r = await run(["tar", "xzf", local, "--exclude=.git", "-C", `${srcDir}.part`], { cwd: RAW });
    if (!r.ok) throw new Error(`untar ${local}: ${r.output}`);
    // The archive holds one top directory: the checkout.
    const top = readdirSync(`${srcDir}.part`);
    renameSync(top.length === 1 && statSync(join(`${srcDir}.part`, top[0]!)).isDirectory() ? join(`${srcDir}.part`, top[0]!) : `${srcDir}.part`, srcDir);
    rmSync(`${srcDir}.part`, { recursive: true, force: true });
    rmSync(local, { force: true });
  }
  const allFiles = filesUnder(srcDir);
  const srcFiles = allFiles.filter((p) => p.endsWith(".rs"));
  const crates = crateNames(srcDir, allFiles);
  /** A metadata source path (relative to the crate) -> the file in the checkout. */
  const resolve = (p: string): string | undefined => {
    if (!p || p.startsWith("/") || p.startsWith("library/")) return undefined;
    if (srcFiles.includes(p)) return p;
    const hits = srcFiles.filter((f) => f.endsWith(`/${p}`));
    return hits.length === 1 ? hits[0] : undefined;
  };
  const parsed = new Map<string, RustFile>();
  const file = (p: string) => {
    if (!parsed.has(p)) parsed.set(p, parseRust(readFileSync(join(srcDir, p), "utf8")));
    return parsed.get(p)!;
  };

  for (const bi of meta.Binary_info_list) {
    const name = `${repo}__${opt}-${backend}__${bi.file}`;
    const unstripped = join(UNSTRIPPED, name);
    const stripped = join(BIN, name);
    if (!existsSync(unstripped)) {
      await fetchMember(`binaries/${bi.file}.zst`, `${unstripped}.zst`);
      await unzstd(`${unstripped}.zst`, unstripped);
      rmSync(`${unstripped}.zst`);
    }
    if (!existsSync(stripped) && !(await strip(unstripped, stripped))) {
      skip("strip failed", bi.functions.length);
      continue;
    }
    const [symbols, code, glibc] = await Promise.all([functionSymbols(unstripped), disassembly(unstripped), glibcImports(unstripped)]);
    // Mangled name -> its addresses; local symbols can carry a `.llvm.<n>` suffix.
    const symbolsByBase = new Map<string, Set<string>>();
    for (const [sym, addr] of symbols) {
      const base = sym.split(".")[0]!;
      symbolsByBase.set(base, (symbolsByBase.get(base) ?? new Set()).add(addr));
    }
    const picked: CorpusCase[] = [];
    const closures: CorpusCase[] = [];
    const seen = new Set<string>();
    const fns = [...bi.functions].sort((a, c) => hash(a.function_name) - hash(c.function_name));
    for (const f of fns) {
      if (!crates.has(crateOf(f.demangled_name))) continue;
      const range0 = f.function_info[0];
      const entry = range0 ? parseInt(range0.rva_start, 16) : NaN;
      const size = range0 ? parseInt(range0.rva_end, 16) - entry : 0;
      const address = `0x${entry.toString(16)}`;
      const where = `${name} ${f.demangled_name}`;
      if (!symbolsByBase.get(f.function_name)?.has(address)) {
        skip("inlined copy (no symbol of its name at rva_start)");
        continue;
      }
      if (seen.has(address)) {
        skip("another name for an address already taken", 1, where);
        continue;
      }
      if (GLUE.test(f.demangled_name)) {
        skip("derived impl or drop glue", 1, where);
        continue;
      }
      if (size < MIN_SIZE) {
        skip(`smaller than ${MIN_SIZE} bytes`, 1, where);
        continue;
      }
      const files = new Map<string, number>();
      for (const l of f.lines) {
        const p = resolve(l.source_file);
        if (p) files.set(p, (files.get(p) ?? 0) + 1);
      }
      const own = resolve(f.source_file) ?? [...files].sort((a, c) => c[1] - a[1])[0]?.[0];
      if (!own) {
        skip("no source line in the checkout", 1, where);
        continue;
      }
      const { name: fn, closure } = fnName(f.demangled_name);
      const rf = file(own);
      const lines = f.lines.filter((l) => resolve(l.source_file) === own).map((l) => l.line_number);
      const hits = (it: FnItem) => lines.filter((n) => n >= it.firstLine && n <= it.lastLine).length;
      const named = rf.fns.filter((it) => it.name === fn);
      const item = named.sort((a, c) => hits(c) - hits(a) || a.end - a.start - (c.end - c.start))[0];
      if (!item || (named.length > 1 && hits(item) === 0)) {
        skip("fn item not found in its source file", 1, where);
        continue;
      }
      seen.add(address);
      const source = rf.src.slice(item.start, item.end);
      const body = rf.m.slice(item.start, item.end);
      const impl = implHeader(rf, item.start);
      const imports = code.get(entry)?.imports ?? new Set<string>();
      const features: Record<string, boolean> = {
        dataset_assemblage_rust: true,
        lang_rust: true,
        compiler_rustc: true,
        [`backend_${backend}`]: true,
        [`opt_${opt}`]: true,
        [`mode_${mode}`]: true,
        has_loop: /\b(loop|while|for)\b/.test(body),
        has_match: /\bmatch\b/.test(body),
        is_method: impl !== undefined,
        is_closure: closure,
        is_generic: /::<|\w</.test(f.demangled_name),
        calls_libc: [...imports].some((n) => glibc.has(n)),
        calls_import: imports.size > 0,
        has_jump_table: code.get(entry)?.indirectJump ?? false,
        size_small: size < 128,
        size_medium: size >= 128 && size < 1024,
        size_large: size >= 1024,
      };
      const c: CorpusCase = {
        id: `${DATASET}/${repo}/${opt}-${backend}/${bi.file}/${address}`,
        dataset: DATASET,
        binary: stripped,
        address,
        function: f.demangled_name,
        unstripped,
        language: "rust",
        compiler: `${meta.Compiler_version.split("\n")[0]} (${meta.Codegen_backend})`,
        opt,
        size,
        // A closure's code is only part of the item that holds it, so the item is context, not its source.
        source: closure ? undefined : source,
        context: [`// ${own}, lines ${item.firstLine}-${item.lastLine}`, ...(impl ? [impl] : []), ...(closure ? [`// the closure is inside:\n${source}`] : [])].join("\n"),
        features,
      };
      (closure ? closures : picked).push(c);
    }
    const kept = [...picked, ...closures].slice(0, PER_BINARY);
    skip(`over ${PER_BINARY} per binary`, picked.length + closures.length - kept.length);
    cases.push(...kept);
    if (kept.length) jobs.set(stripped, kept.map((c) => c.address));
    console.log(`${name}: kept ${kept.length} (${picked.length} functions, ${closures.length} closures found)`);
  }
});
cases.sort((a, c) => a.id.localeCompare(c.id));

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
  const refs = await allReferences([...jobs].map(([binary, addresses]) => ({ binary, addresses })), 4, 4);
  for (const c of cases) {
    const r = refs.get(c.binary);
    if (r?.ida || r?.ghidra) c.refs = r;
  }
  writeManifest(DATASET, cases);
}

const count = (f: (c: CorpusCase) => string) => Object.fromEntries([...cases.reduce((m, c) => m.set(f(c), (m.get(f(c)) ?? 0) + 1), new Map<string, number>())].sort());
console.log(JSON.stringify({ cases: cases.length, byBuild: count((c) => `${c.opt} ${c.features.backend_gcc ? "gcc" : "llvm"}`), byRepo: count((c) => c.id.split("/")[1]!), skipped: Object.fromEntries(skipped), examples: Object.fromEntries(examples) }, null, 1));
console.log(`manifest: ${join(DIR, "manifest.jsonl")}`);
