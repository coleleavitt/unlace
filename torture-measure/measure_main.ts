// unlace's exec results on a dataset's cases: bun measure.ts <unlace> <dataset> <out.jsonl> [--sample N] [--jobs N] [--ids file]
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { loadDataset } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { execCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/exec.ts";

const [unlace, dataset, out] = process.argv.slice(2);
const arg = (f: string) => { const i = process.argv.indexOf(f); return i >= 0 ? process.argv[i + 1] : undefined; };
let cases = loadDataset(dataset!);
if (arg("--ids")) { const ids = new Set(readFileSync(arg("--ids")!, "utf8").split("\n").filter(Boolean)); cases = cases.filter((c) => ids.has(c.id)); }
const n = Number(arg("--sample") ?? cases.length);
// deterministic shuffle
let x = 12345;
const rand = () => (x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296;
cases = cases.map((c) => [rand(), c] as const).sort((a, b) => a[0] - b[0]).map(([, c]) => c).slice(0, n);
const done = new Set(existsSync(out!) ? readFileSync(out!, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l).id) : []);
cases = cases.filter((c) => !done.has(c.id));
const scratch = process.env.SCRATCH ?? "/tmp/theseus-measure";
let next = 0;
let finished = 0;
await Promise.all(Array.from({ length: Number(arg("--jobs") ?? 4) }, async () => {
  while (next < cases.length) {
    const c = cases[next++]!;
    const t0 = Date.now();
    const r = await execCase(unlace!, c, scratch, { UNLACE_SPECS: "/home/cole/RustProjects/active/unlace-theseus/specs" });
    appendFileSync(out!, JSON.stringify({ id: c.id, compiler: c.compiler, opt: c.opt, status: r.status, errorClass: r.errorClass, detail: r.detail.slice(0, 1500), ms: Date.now() - t0 }) + "\n");
    if (++finished % 50 === 0) console.log(`${finished}/${cases.length}`);
  }
}));
console.log("done");
