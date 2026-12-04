// angr's references for a dataset already ingested: dump_angr.py on the cases'
// binaries (common.ts angrReferences), then the manifest rewritten, which sets
// refs.angr on every case angr has output for. With --tool retdec, RetDec's instead
// (common.ts retdecReferences, refs.retdec).
//   bun theseus/ingest/angr_refs.ts <dataset> [--tool angr|retdec] [--ids FILE] [--limit N] [--seed N] [--jobs N] [--seconds N]
// --ids: only the cases listed in FILE (one id per line); --limit: N cases in an
// order shuffled by --seed; --seconds: angr's time limit per function (default 120),
// or RetDec's per binary (default 1800).
import { existsSync, readFileSync } from "node:fs";
import { loadDataset } from "../harness/corpus.ts";
import { angrReferences, retdecReferences, writeManifest } from "./common.ts";

const dataset = process.argv[2];
if (!dataset) throw new Error("usage: bun theseus/ingest/angr_refs.ts <dataset> [--tool angr|retdec] [--ids FILE] [--limit N] [--seed N] [--jobs N] [--seconds N]");
const arg = (name: string) => {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
};

let cases = loadDataset(dataset).filter((c) => !c.whole && c.address);
const idsFile = arg("--ids");
if (idsFile) {
  const ids = new Set(readFileSync(idsFile, "utf8").split("\n").filter(Boolean));
  cases = cases.filter((c) => ids.has(c.id));
}
const limit = arg("--limit");
if (limit) {
  let x = Number(arg("--seed") ?? 1) >>> 0 || 1;
  const rand = () => (x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296;
  cases = cases.map((c) => [rand(), c] as const).sort((a, b) => a[0] - b[0]).slice(0, Number(limit)).map(([, c]) => c);
}
const byBinary = new Map<string, Set<string>>();
for (const c of cases) byBinary.set(c.binary, (byBinary.get(c.binary) ?? new Set()).add(c.address));
const tool = arg("--tool") ?? "angr";
if (tool !== "angr" && tool !== "retdec") throw new Error(`--tool ${tool}: angr or retdec`);
console.error(`${dataset}: ${tool} on ${cases.length} functions of ${byBinary.size} binaries`);

const t0 = performance.now();
const jobs = [...byBinary].map(([binary, addrs]) => ({ binary, addresses: [...addrs] }));
const parallel = Number(arg("--jobs") ?? 4);
if (!Number.isInteger(parallel) || parallel < 1) throw new Error(`--jobs ${arg("--jobs")}: a positive integer`);
const seconds = arg("--seconds") ? Number(arg("--seconds")) : undefined;
// A time limit that is not a number would record every function as failed, and a failed function is not run again.
if (seconds !== undefined && !(seconds > 0)) throw new Error(`--seconds ${arg("--seconds")}: a positive number`);
const outputs = tool === "angr" ? await angrReferences(dataset, jobs, { parallel, seconds }) : await retdecReferences(dataset, jobs, { parallel, seconds });

// The manifest is read again (it may have changed while the tool ran); writeManifest sets refs.<tool> from refs/.
const path = writeManifest(dataset, loadDataset(dataset));
const all = loadDataset(dataset);
console.log(`${path}: ${all.filter((c) => c.refs?.[tool]).length} of ${all.length} cases have ${tool}'s output`);
const maps = new Map([...outputs].map(([binary, path]) => [binary, { path, text: JSON.parse(readFileSync(path, "utf8")) as Record<string, string> }]));

// What this run asked for: the failures and the time per function (angr) or per binary (RetDec).
const asked = cases.filter((c) => maps.get(c.binary)?.text[c.address] !== undefined);
const failed = asked.filter((c) => maps.get(c.binary)!.text[c.address]!.startsWith("// decompile failed"));
const reasons = new Map<string, number>();
for (const c of failed) {
  const r = maps.get(c.binary)!.text[c.address]!.replace(/^\/\/ decompile failed: /, "").replace(/0x[0-9a-f]+|\d+/g, "N").slice(0, 80);
  reasons.set(r, (reasons.get(r) ?? 0) + 1);
}
const times: number[] = [];
const cfg: number[] = [];
for (const [, m] of maps) {
  const metaPath = m.path.replace(/\.json$/, ".meta.json");
  if (!existsSync(metaPath)) continue;
  const meta = JSON.parse(readFileSync(metaPath, "utf8"));
  cfg.push(meta.cfg_seconds ?? meta.seconds);
  for (const c of cases) if (maps.get(c.binary) === m && meta.times?.[c.address] !== undefined) times.push(meta.times[c.address]);
}
const pct = (xs: number[], p: number) => [...xs].sort((a, b) => a - b)[Math.min(xs.length - 1, Math.floor(p * xs.length))] ?? 0;
console.log(`${asked.length} of ${cases.length} functions have output; ${failed.length} failed (${((100 * failed.length) / Math.max(1, asked.length)).toFixed(1)}%)`);
for (const [r, n] of [...reasons].sort((a, b) => b[1] - a[1]).slice(0, 15)) console.log(`  ${String(n).padStart(5)}  ${r}`);
if (times.length) console.log(`per function: median ${pct(times, 0.5)} s, p90 ${pct(times, 0.9)} s, max ${pct(times, 1)} s, mean ${(times.reduce((a, b) => a + b, 0) / times.length).toFixed(2)} s`);
console.log(`${tool === "angr" ? "CFG" : "run"} per binary: median ${pct(cfg, 0.5)} s, max ${pct(cfg, 1)} s; wall ${((performance.now() - t0) / 1000).toFixed(0)} s`);
