// The measured sample: C cases with a test and both references, stratified by
// dataset x compiler x opt level, the same number from each stratum (all of a
// smaller one), each stratum shuffled by the seed.
//   bun run sample.ts [per-stratum=35] [seed=1] > sample.txt
import { existsSync } from "node:fs";
import { loadDataset } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";

const per = Number(process.argv[2] ?? 35);
let x = Number(process.argv[3] ?? 1) >>> 0 || 1;
const rand = () => (x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296;
const strata = new Map<string, string[]>();
for (const d of ["humaneval", "mbpp", "exebench"]) {
  for (const c of loadDataset(d)) {
    if (c.language !== "c" || !c.exec || !c.function || !c.refs?.ida || !c.refs?.ghidra) continue;
    if (!existsSync(c.refs.ida) || !existsSync(c.refs.ghidra)) continue;
    const key = `${d}/${c.compiler}/${c.opt}`;
    if (!strata.has(key)) strata.set(key, []);
    strata.get(key)!.push(c.id);
  }
}
for (const [, ids] of [...strata].sort(([a], [b]) => a.localeCompare(b))) {
  const picked = ids.map((id) => [rand(), id] as const).sort((a, b) => a[0] - b[0]).slice(0, per);
  for (const [, id] of picked) console.log(id);
}
