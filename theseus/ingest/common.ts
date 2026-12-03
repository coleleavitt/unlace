// Shared helpers for the ingest scripts: compiling, stripping, symbols, and
// the reference decompilers (IDA 9.5 and Ghidra 12.1) run once per binary.
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, DATASETS } from "../harness/corpus.ts";

export { DATASETS, type CorpusCase };

/** Scripts the references run: dump_ida.py and the Ghidra scripts next to this file. */
const HERE = import.meta.dir;
const GHIDRA_HEADLESS = process.env.GHIDRA_HEADLESS ?? "/usr/share/ghidra/support/analyzeHeadless";

export function datasetDir(dataset: string): string {
  const dir = join(DATASETS, dataset);
  mkdirSync(dir, { recursive: true });
  return dir;
}

export function writeManifest(dataset: string, cases: CorpusCase[]): string {
  const path = join(datasetDir(dataset), "manifest.jsonl");
  writeFileSync(path, cases.map((c) => JSON.stringify(c)).join("\n") + (cases.length ? "\n" : ""));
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

/** The text of one reference output, or undefined. */
export function refText(path: string | undefined, address: string): string | undefined {
  if (!path || !existsSync(path)) return undefined;
  return (JSON.parse(readFileSync(path, "utf8")) as Record<string, string>)[address];
}
