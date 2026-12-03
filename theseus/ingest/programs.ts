// Whole programs: each case is one binary, every function decompiled into one
// project (`unlace decompile-project`) and compiled. Errors that only show when
// the functions meet in one header (an import declared with no parameters and
// called with three, two declarations of one name) never reach a one-function case.
//   bun theseus/ingest/programs.ts [--max 150] [--min-functions 20] [--max-functions 300]
import { basename } from "node:path";
import { run } from "theseus";
import { type CorpusCase, DATASETS, loadDataset } from "../harness/corpus.ts";
import { pool, writeManifest } from "./common.ts";

const arg = (flag: string, fallback: number) => {
  const i = process.argv.indexOf(flag);
  if (i < 0) return fallback;
  const v = Number(process.argv[i + 1]);
  if (!Number.isFinite(v)) throw new Error(`${flag} needs a number, got ${process.argv[i + 1]}`);
  return v;
};
const MAX = arg("--max", 150);
const MIN_FNS = arg("--min-functions", 20);
const MAX_FNS = arg("--max-functions", 300);
const UNLACE = process.env.UNLACE ?? "unlace";

// Candidates: the distinct C and C++ binaries of the datasets that hold whole programs.
const seen = new Map<string, CorpusCase>();
for (const d of ["usrbin", "decbench"]) {
  for (const c of loadDataset(d)) {
    if ((c.language === "c" || c.language === "cpp") && !seen.has(c.binary)) seen.set(c.binary, c);
  }
}
console.log(`${seen.size} candidate binaries under ${DATASETS}`);

const counted = await pool([...seen.values()], 8, async (c) => {
  const r = await run([UNLACE, "functions", c.binary], { cwd: "/tmp", tail: 100_000 });
  if (!r.ok) console.log(`${c.binary}: unlace functions failed, left out: ${r.output.split("\n").slice(-1)[0]}`);
  return { c, functions: r.ok ? r.output.split("\n").filter((l) => /^0x[0-9a-f]+\t/.test(l)).length : 0 };
});
const fit = counted
  .filter((x) => x.functions >= MIN_FNS && x.functions <= MAX_FNS)
  .sort((a, b) => (a.c.size ?? 0) - (b.c.size ?? 0) || a.c.binary.localeCompare(b.c.binary));
// A spread over the source datasets, then by size, so one dataset does not fill the sample.
const byDataset = new Map<string, typeof fit>();
for (const x of fit) byDataset.set(x.c.dataset, [...(byDataset.get(x.c.dataset) ?? []), x]);
const picked: typeof fit = [];
for (let i = 0; picked.length < MAX; i++) {
  let added = false;
  for (const xs of byDataset.values()) {
    if (xs[i] && picked.length < MAX) {
      picked.push(xs[i]!);
      added = true;
    }
  }
  if (!added) break;
}

const cases: CorpusCase[] = picked.map(({ c, functions }) => ({
  id: `programs/${c.dataset}/${basename(c.binary)}`,
  dataset: "programs",
  binary: c.binary,
  address: "",
  whole: true,
  language: c.language,
  compiler: c.compiler,
  opt: c.opt,
  features: {
    dataset_programs: true,
    [`from_${c.dataset}`]: true,
    [`lang_${c.language}`]: true,
    ...(c.compiler ? { [`compiler_${c.compiler}`]: true } : {}),
    ...(c.opt ? { [`opt_${c.opt}`]: true } : {}),
    [functions < 80 ? "functions_few" : functions < 160 ? "functions_some" : "functions_many"]: true,
  },
}));
console.log(`${fit.length} binaries with ${MIN_FNS}..${MAX_FNS} functions; ${cases.length} kept`);
console.log(writeManifest("programs", cases));
