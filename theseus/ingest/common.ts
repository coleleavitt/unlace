// Shared helpers for the ingest scripts: compiling, stripping, symbols, and
// the reference decompilers (IDA 9.5, Ghidra 12.1, angr and RetDec) run once per binary.
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, DATASETS } from "../harness/corpus.ts";

export { DATASETS, type CorpusCase };

/** Scripts the references run: dump_ida.py and the Ghidra scripts next to this file. */
const HERE = import.meta.dir;
const GHIDRA_HEADLESS = process.env.GHIDRA_HEADLESS ?? "/usr/share/ghidra/support/analyzeHeadless";
/** angr's own Python: a uv venv with angr installed as a tool (`uv pip install --python <venv> angr`). */
const ANGR_PYTHON = process.env.ANGR_PYTHON ?? join(homedir(), ".local", "share", "theseus-tools", "angr", "bin", "python");
/** RetDec's decompiler: its prebuilt Linux release (avast/retdec v5.0) unpacked. */
const RETDEC = process.env.RETDEC ?? join(homedir(), ".local", "share", "theseus-tools", "retdec", "bin", "retdec-decompiler");

export function datasetDir(dataset: string): string {
  const dir = join(DATASETS, dataset);
  mkdirSync(dir, { recursive: true });
  return dir;
}

/**
 * Write a dataset's manifest: a new file renamed over the old one, so a running target
 * never reads half of it. The references added after ingest (angr_refs.ts: angr, RetDec)
 * live only in refs/; each case gets every one whose output for its binary has its address,
 * so an ingest script that writes the manifest again keeps them.
 */
export function writeManifest(dataset: string, cases: CorpusCase[]): string {
  const path = join(datasetDir(dataset), "manifest.jsonl");
  const outputs = new Map<string, Record<string, string> | undefined>();
  const withRefs = cases.map((c) => {
    if (c.whole) return c;
    const found: Record<string, string> = {};
    for (const tool of ["angr", "retdec"] as const) {
      const json = join(datasetDir(dataset), "refs", `${basename(c.binary)}.${tool}.json`);
      if (!outputs.has(json)) outputs.set(json, existsSync(json) ? JSON.parse(readFileSync(json, "utf8")) : undefined);
      if (outputs.get(json)?.[c.address] !== undefined) found[tool] = json;
    }
    return Object.keys(found).length ? { ...c, refs: { ...c.refs, ...found } } : c;
  });
  writeFileSync(`${path}.tmp`, withRefs.map((c) => JSON.stringify(c)).join("\n") + (withRefs.length ? "\n" : ""));
  renameSync(`${path}.tmp`, path);
  return path;
}

/** Run up to `limit` jobs at once, in order of `items`. */
export async function pool<T, R>(items: T[], limit: number, job: (item: T, index: number) => Promise<R>): Promise<R[]> {
  const out: R[] = new Array(items.length);
  let next = 0;
  await Promise.all(
    Array.from({ length: Math.min(limit, items.length) }, async () => {
      while (next < items.length) {
        const i = next++;
        out[i] = await job(items[i]!, i);
      }
    }),
  );
  return out;
}

/** `strip -o out in`. */
export async function strip(input: string, output: string): Promise<boolean> {
  return (await run(["strip", "-o", output, input], { cwd: tmpdir() })).ok;
}

/** Defined function symbols of an unstripped binary: name -> "0x…" address. */
export async function functionSymbols(binary: string): Promise<Map<string, string>> {
  const r = await run(["nm", "--defined-only", binary], { cwd: tmpdir(), tail: 1_000_000 });
  const out = new Map<string, string>();
  for (const line of r.output.split("\n")) {
    const m = line.match(/^([0-9a-f]+)\s+[Tt]\s+(\S+)$/);
    if (m) out.set(m[2]!, `0x${m[1]!.replace(/^0+(?=.)/, "")}`);
  }
  return out;
}

export interface RefJob {
  /** The stripped binary; its basename must be unique within the dataset. */
  binary: string;
  addresses: string[];
}

/**
 * IDA's and Ghidra's output for every job's addresses, written to
 * <dataset>/refs/<basename>.{ida,ghidra}.json and returned per binary.
 * A binary whose JSON already holds every address of its job is not run again.
 */
export async function references(dataset: string, jobs: RefJob[], opts: { ida?: boolean; ghidra?: boolean; idaParallel?: number } = {}): Promise<Map<string, { ida?: string; ghidra?: string }>> {
  const refs = join(datasetDir(dataset), "refs");
  mkdirSync(refs, { recursive: true });
  const out = new Map<string, { ida?: string; ghidra?: string }>();
  // A reference file from an earlier run is reused only if it has every address asked for now.
  const covers = (json: string, j: RefJob) => {
    if (!existsSync(json)) return false;
    const have = JSON.parse(readFileSync(json, "utf8")) as Record<string, string>;
    return j.addresses.every((a) => a in have);
  };
  for (const j of jobs) {
    const name = basename(j.binary);
    writeFileSync(join(refs, `${name}.addrs`), j.addresses.join("\n") + "\n");
    out.set(j.binary, {});
  }
  if (opts.ida !== false) {
    await pool(jobs, opts.idaParallel ?? 4, async (j) => {
      const name = basename(j.binary);
      const json = join(refs, `${name}.ida.json`);
      if (!covers(json, j)) {
        // IDA writes its database next to the input: work on a copy in a scratch directory.
        const work = mkdtempSync(join(tmpdir(), "theseus-ida-"));
        copyFileSync(j.binary, join(work, name));
        await run(["timeout", "3600", "idat", "-A", `-S${HERE}/dump_ida.py ${join(refs, `${name}.addrs`)} ${json}`, `-L${join(work, "ida.log")}`, join(work, name)], { cwd: work, env: { TVHEADLESS: "1" } });
        rmSync(work, { recursive: true, force: true });
      }
      if (existsSync(json)) out.get(j.binary)!.ida = json;
    });
  }
  if (opts.ghidra !== false) {
    // One analyzeHeadless run imports every binary; the script finds each program's
    // addresses and output by its name. Ghidra refuses project paths with a dot-prefixed
    // element, so the project and the import directory live under /tmp.
    const todo = jobs.filter((j) => !covers(join(refs, `${basename(j.binary)}.ghidra.json`), j));
    if (todo.length) {
      const work = mkdtempSync(join("/tmp", "theseus-ghidra-"));
      const inputs = join(work, "in");
      mkdirSync(inputs);
      mkdirSync(join(work, "proj"));
      for (const j of todo) symlinkSync(j.binary, join(inputs, basename(j.binary)));
      await run(
        ["timeout", "14400", GHIDRA_HEADLESS, join(work, "proj"), "p", "-import", inputs, "-recursive", "-scriptPath", HERE, "-postScript", "DumpDecompDir.java", refs, refs, "-deleteProject", "-max-cpu", "8"],
        { cwd: work, tail: 50 },
      );
      rmSync(work, { recursive: true, force: true });
    }
    for (const j of jobs) {
      const json = join(refs, `${basename(j.binary)}.ghidra.json`);
      if (existsSync(json)) out.get(j.binary)!.ghidra = json;
    }
  }
  return out;
}

/**
 * angr's output for every job's addresses, written to <dataset>/refs/<basename>.angr.json
 * (and <basename>.angr.meta.json: angr's version, its flavor (c, rust or go), the CFG's
 * time and each function's) and returned per binary. dump_angr.py resumes a map that
 * lacks some of the addresses, so a binary is run only for the addresses it has not done.
 * A binary larger than `scopeBytes` gets its CFG from the listed functions only.
 */
export async function angrReferences(dataset: string, jobs: RefJob[], opts: { parallel?: number; seconds?: number; scopeBytes?: number } = {}): Promise<Map<string, string>> {
  const refs = join(datasetDir(dataset), "refs");
  mkdirSync(refs, { recursive: true });
  const seconds = opts.seconds ?? 120;
  // A run that stops before its first function records its functions as failed (below): a missing
  // or broken angr must stop here instead.
  const angr = await run([ANGR_PYTHON, "-c", "import angr"], { cwd: tmpdir() });
  if (!angr.ok) throw new Error(`${ANGR_PYTHON} cannot import angr:\n${angr.output}`);
  const out = new Map<string, string>();
  await pool(jobs, opts.parallel ?? 4, async (j) => {
    const json = join(refs, `${basename(j.binary)}.angr.json`);
    const missing = () => {
      const done = existsSync(json) ? (JSON.parse(readFileSync(json, "utf8")) as Record<string, string>) : {};
      return j.addresses.filter((a) => !(a in done));
    };
    // A function that brings angr down is recorded as failed before it starts, so each
    // run that dies still makes progress; the next run resumes after it.
    let why = "";
    for (let todo = missing(), last = Infinity; todo.length && todo.length < last; last = todo.length, todo = missing()) {
      const work = mkdtempSync(join(tmpdir(), "theseus-angr-"));
      writeFileSync(join(work, "addrs"), todo.join("\n") + "\n");
      const scope = statSync(j.binary).size > (opts.scopeBytes ?? 8 << 20) ? ["--scope"] : [];
      // angr is pure Python: bound its memory, and the whole run by its functions' limits. Its stderr
      // goes to stdout, before the status line: run() puts stderr after all of stdout.
      const limit = 600 + seconds * todo.length;
      const cmd = ["timeout", String(limit), ANGR_PYTHON, join(HERE, "dump_angr.py"), j.binary, join(work, "addrs"), json, "--seconds", String(seconds), ...scope];
      const r = await run(["sh", "-c", `ulimit -v ${16 << 20}; "$@" 2>&1; echo "exit status $?"`, "sh", ...cmd], { cwd: work, tail: 20 });
      rmSync(work, { recursive: true, force: true });
      const lines = r.output.split("\n");
      const status = Number(lines.pop()?.replace("exit status ", ""));
      why = status === 124 ? `angr ran past the run's time limit of ${limit} s` : `angr exited with status ${status}${lines.length ? `: ${lines.at(-1)}` : ""}`;
    }
    // A run that made no progress stopped before its first function (building the CFG):
    // its functions are recorded as failed, so the binary is not run again.
    const left = missing();
    if (left.length) {
      const done = existsSync(json) ? (JSON.parse(readFileSync(json, "utf8")) as Record<string, string>) : {};
      for (const a of left) done[a] = `// decompile failed: ${why}`;
      writeFileSync(`${json}.tmp`, JSON.stringify(done));
      renameSync(`${json}.tmp`, json);
    }
    if (existsSync(json)) out.set(j.binary, json);
  });
  return out;
}

/**
 * RetDec's output for every job's addresses: one run per binary decompiles the functions
 * at the addresses (--select-ranges, each address's first byte), written to
 * <dataset>/refs/<basename>.retdec.json, a map from each address to its function or to
 * "// decompile failed: <reason>", and <basename>.retdec.c, RetDec's whole output: the
 * prototypes and the globals (each commented with its address) the functions use.
 * <basename>.retdec.meta.json records the run's time. A binary whose JSON already holds every
 * address of its job is not run again; a run adds its addresses to the JSON.
 */
export async function retdecReferences(dataset: string, jobs: RefJob[], opts: { parallel?: number; seconds?: number } = {}): Promise<Map<string, string>> {
  const refs = join(datasetDir(dataset), "refs");
  mkdirSync(refs, { recursive: true });
  const out = new Map<string, string>();
  await pool(jobs, opts.parallel ?? 4, async (j) => {
    const name = basename(j.binary);
    const json = join(refs, `${name}.retdec.json`);
    const done = existsSync(json) ? (JSON.parse(readFileSync(json, "utf8")) as Record<string, string>) : {};
    if (!j.addresses.every((a) => a in done)) {
      const work = mkdtempSync(join(tmpdir(), "theseus-retdec-"));
      const ranges = j.addresses.map((a) => `${a}-0x${(BigInt(a) + 1n).toString(16)}`).join(",");
      const t0 = performance.now();
      const r = await run(
        ["timeout", String(opts.seconds ?? 1800), RETDEC, "-s", "--cleanup", "--backend-no-time-varying-info", "--max-memory", String(16 * 2 ** 30), "--select-ranges", ranges, "-o", join(work, "out.c"), j.binary],
        { cwd: work, tail: 20 },
      );
      const seconds = Math.round((performance.now() - t0) / 100) / 10;
      const text = existsSync(join(work, "out.c")) ? readFileSync(join(work, "out.c"), "utf8") : "";
      const fns = new Map<string, string>();
      for (const m of text.matchAll(/^\/\/ Address range: (0x[0-9a-f]+) - 0x[0-9a-f]+\n[\s\S]*?^\}$/gm)) fns.set(`0x${BigInt(m[1]!).toString(16)}`, m[0]);
      const why = text ? "RetDec printed no function at this address" : `RetDec failed: ${r.output.split("\n").filter(Boolean).slice(-1)[0] ?? "no output"}`;
      // A failed run does not replace an output an earlier run already has.
      const kept = (a: string) => (done[a] !== undefined && !done[a].startsWith("// decompile failed") ? done[a] : undefined);
      writeFileSync(`${json}.tmp`, JSON.stringify({ ...done, ...Object.fromEntries(j.addresses.map((a) => [a, fns.get(a) ?? kept(a) ?? `// decompile failed: ${why}`])) }));
      renameSync(`${json}.tmp`, json);
      if (text) writeFileSync(join(refs, `${name}.retdec.c`), text);
      writeFileSync(join(refs, `${name}.retdec.meta.json`), JSON.stringify({ version: "5.0", seconds, functions: j.addresses.length }));
      rmSync(work, { recursive: true, force: true });
    }
    out.set(j.binary, json);
  });
  return out;
}

/** The text of one reference output, or undefined. */
export function refText(path: string | undefined, address: string): string | undefined {
  if (!path || !existsSync(path)) return undefined;
  return (JSON.parse(readFileSync(path, "utf8")) as Record<string, string>)[address];
}
