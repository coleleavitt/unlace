// Tables from measure.ts results: per decompiler verdicts, by stratum, the
// cross-tables against unlace, and the build-error classes.
//   bun run report.ts unlace=<jsonl> ida=<jsonl> [ghidra=<jsonl>]
import { readFileSync } from "node:fs";

interface Row {
  id: string;
  dataset: string;
  compiler: string;
  opt: string;
  status: string;
  errorClass?: string;
}
const runs = new Map<string, Map<string, Row>>();
for (const arg of process.argv.slice(2)) {
  const [name, path] = arg.split("=") as [string, string];
  runs.set(name, new Map(readFileSync(path, "utf8").split("\n").filter(Boolean).map((l) => [JSON.parse(l).id, JSON.parse(l) as Row])));
}
const names = [...runs.keys()];
const ids = [...runs.get(names[0]!)!.keys()].filter((id) => names.every((n) => runs.get(n)!.has(id)));
const STATUSES = ["pass", "fail", "build_error", "skipped", "no_output", "harness_error"];

const table = (head: string[], rows: (string | number)[][]) =>
  [`| ${head.join(" | ")} |`, `|${head.map(() => "---").join("|")}|`, ...rows.map((r) => `| ${r.join(" | ")} |`)].join("\n");
const count = (rows: Row[], s: string) => rows.filter((r) => r.status === s).length;

console.log(`## Verdicts (${ids.length} cases)\n`);
console.log(table(["decompiler", ...STATUSES, "pass % of built+run"], names.map((n) => {
  const rows = ids.map((id) => runs.get(n)!.get(id)!);
  const ran = count(rows, "pass") + count(rows, "fail") + count(rows, "build_error");
  return [n, ...STATUSES.map((s) => count(rows, s)), ran ? ((100 * count(rows, "pass")) / ran).toFixed(1) : "-"];
})));

for (const key of ["dataset", "compiler", "opt"] as const) {
  const values = [...new Set(ids.map((id) => runs.get(names[0]!)!.get(id)![key]))].sort();
  console.log(`\n## Pass / fail / build_error by ${key}\n`);
  console.log(table([key, "n", ...names], values.map((v) => {
    const sel = ids.filter((id) => runs.get(names[0]!)!.get(id)![key] === v);
    return [v, sel.length, ...names.map((n) => {
      const rows = sel.map((id) => runs.get(n)!.get(id)!);
      return `${count(rows, "pass")} / ${count(rows, "fail")} / ${count(rows, "build_error")}`;
    })];
  })));
}

const verdict = (r: Row) => (r.status === "pass" || r.status === "fail" || r.status === "build_error" ? r.status : "other");
for (let i = 0; i < names.length; i++) {
  for (let j = i + 1; j < names.length; j++) {
    const [a, b] = [names[i]!, names[j]!];
    console.log(`\n## ${a} (rows) x ${b} (columns)\n`);
    const vs = ["pass", "fail", "build_error", "other"];
    console.log(table([`${a} \\ ${b}`, ...vs], vs.map((va) => [va, ...vs.map((vb) => ids.filter((id) => verdict(runs.get(a)!.get(id)!) === va && verdict(runs.get(b)!.get(id)!) === vb).length)])));
    for (const [x, y] of [[a, b], [b, a]] as const) {
      const hits = ids.filter((id) => runs.get(x)!.get(id)!.status === "fail" && runs.get(y)!.get(id)!.status === "pass");
      console.log(`\n${x} builds and fails while ${y} passes (${hits.length}): ${hits.join(", ")}`);
    }
  }
}

for (const n of names) {
  const classes = new Map<string, number>();
  for (const id of ids) {
    const r = runs.get(n)!.get(id)!;
    if (r.status === "build_error") classes.set(r.errorClass ?? "?", (classes.get(r.errorClass ?? "?") ?? 0) + 1);
  }
  console.log(`\n## ${n} build-error classes\n`);
  console.log(table(["class", "n"], [...classes].sort((x, y) => y[1] - x[1])));
}
