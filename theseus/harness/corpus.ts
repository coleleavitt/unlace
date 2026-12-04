// The corpus: every dataset's functions in one case format.
//
// An ingest script (theseus/ingest/<dataset>.ts) writes
// <datasets>/<dataset>/manifest.jsonl, one CorpusCase per line, plus the
// binaries and the reference outputs it names. The target reads every
// manifest under the datasets root and samples across them.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";

/** Where the datasets live: THESEUS_DATASETS, else ~/.cache/theseus/datasets. */
export const DATASETS = process.env.THESEUS_DATASETS ?? join(homedir(), ".cache", "theseus", "datasets");

export interface CorpusCase {
  /** Unique across datasets: "<dataset>/<rest>". */
  id: string;
  dataset: string;
  /** The stripped binary unlace and the references decompile. */
  binary: string;
  /** The function's entry in `binary`, "0x…". */
  address: string;
  /** The function's source name, when known. */
  function?: string;
  /** The same binary with its symbols, when there is one: names for the callees and globals. */
  unstripped?: string;
  language: "c" | "cpp" | "rust" | "go" | "unknown";
  compiler?: string;
  opt?: string;
  /** Function size in bytes, when known. */
  size?: number;
  /** The function's source text, when known. */
  source?: string;
  /** Declarations the source needs (headers, types, helpers), when known. */
  context?: string;
  /** A test the decompiled function must pass: a harness that calls it, or the program it came from. */
  exec?: HarnessTest | ProgramTest;
  /** JSON files mapping "0x…" addresses to IDA's, Ghidra's, angr's and RetDec's output for `binary`. */
  refs?: { ida?: string; ghidra?: string; angr?: string; retdec?: string };
  /** Sampling strata: dataset, language, compiler, opt and shape flags. */
  features: Record<string, boolean>;
  /** The case is the whole program: every function decompiled into one project and compiled (`address` is empty). */
  whole?: boolean;
}

/**
 * `harness` is a C translation unit that declares `function` with its source
 * prototype, calls it and exits 0 on success; the target links it with unlace's
 * recompiled output.
 */
export interface HarnessTest {
  harness: string;
  cflags?: string[];
  ldflags?: string[];
  timeout_ms?: number;
}

/**
 * The program `function` came from is the test (a compiler's execution test
 * suite: GCC's c-torture, LLVM's SingleSource; GNU coreutils). `object` is its
 * object file, built -fPIC with semantic interposition, so every use of a global
 * function goes through its symbol. The target links a copy in which `function`
 * is weak with unlace's C, which defines it, and runs it once (ProgramRun) or
 * under the program's tests in its own test suite (SuiteTest).
 */
export type ProgramTest = ProgramRun | SuiteTest;

interface ProgramLink {
  object: string;
  /** For unlace's unit. */
  cflags?: string[];
  /** For the link: the original's libraries and options. */
  ldflags?: string[];
  /** For the run, or for each test of the suite. */
  timeout_ms?: number;
}

/**
 * One run with `args` and the file `stdin` as its input (/dev/null when absent);
 * it passes when it prints what the original printed: the file `expected` holds
 * the original's stdout and stderr, then "exit <status>".
 * `tolerance` lets numbers in the output differ as the test suite allows
 * (fpcmp's -r and -a).
 */
export interface ProgramRun extends ProgramLink {
  expected: string;
  args?: string[];
  stdin?: string;
  tolerance?: { relative?: number; absolute?: number };
}

/**
 * The program's tests in its test suite, each run as `make check TESTS=<test>`
 * runs it, in a copy of the configured build tree `tree` made of links, in which
 * `program` (its path in the tree) is the relinked program. `runner` runs one
 * test: its argument is the test, its working directory the copy, its exit
 * status the test's. It passes when each of `tests`, which all passed with the
 * original, exits 0.
 */
export interface SuiteTest extends ProgramLink {
  tree: string;
  program: string;
  runner: string;
  tests: string[];
}

/** The datasets to sample: THESEUS_DATASET_LIST (comma-separated), else every directory with a manifest. */
export function datasetNames(): string[] {
  const listed = process.env.THESEUS_DATASET_LIST?.split(",").map((s) => s.trim()).filter(Boolean);
  if (listed?.length) {
    const missing = listed.filter((d) => !existsSync(join(DATASETS, d, "manifest.jsonl")));
    if (missing.length) throw new Error(`THESEUS_DATASET_LIST names datasets with no manifest under ${DATASETS}: ${missing.join(", ")}`);
    return listed;
  }
  if (!existsSync(DATASETS)) return [];
  return readdirSync(DATASETS).filter((d) => existsSync(join(DATASETS, d, "manifest.jsonl"))).sort();
}

const cache = new Map<string, { mtime: number; cases: CorpusCase[] }>();

/** A dataset's cases, read again when an ingest rewrites its manifest (references land after the cases). */
export function loadDataset(name: string): CorpusCase[] {
  const path = join(DATASETS, name, "manifest.jsonl");
  if (!existsSync(path)) return [];
  const mtime = statSync(path).mtimeMs;
  let entry = cache.get(name);
  if (!entry || entry.mtime !== mtime) {
    entry = { mtime, cases: readFileSync(path, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l) as CorpusCase) };
    cache.set(name, entry);
  }
  return entry.cases;
}

export function allCases(): CorpusCase[] {
  return datasetNames().flatMap(loadDataset);
}

export function caseById(id: string): CorpusCase | undefined {
  return loadDataset(id.split("/")[0]!).find((c) => c.id === id);
}

/**
 * n cases: first up to three per boosted stratum, then the rest spread evenly
 * over the datasets, each dataset's order shuffled by the seed.
 */
export function sample(n: number, seed: number, boost: string[][]): CorpusCase[] {
  let x = seed >>> 0 || 1;
  const rand = () => (x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296;
  const shuffle = <T>(xs: T[]) => xs.map((c) => [rand(), c] as const).sort((a, b) => a[0] - b[0]).map(([, c]) => c);
  const byDataset = datasetNames().map((d) => shuffle(loadDataset(d)));
  const picked = new Set<CorpusCase>();
  for (const stratum of boost) {
    const hits = shuffle(byDataset.flat().filter((c) => stratum.every((f) => c.features[f]) && !picked.has(c)));
    for (const c of hits.slice(0, 3)) picked.add(c);
  }
  for (let round = 0; picked.size < n; round++) {
    let added = false;
    for (const cases of byDataset) {
      const c = cases[round];
      if (c && !picked.has(c)) {
        picked.add(c);
        added = true;
        if (picked.size >= n) break;
      }
    }
    if (!added && byDataset.every((cases) => round >= cases.length)) break;
  }
  return [...picked].slice(0, n);
}
