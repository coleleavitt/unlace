// ExeBench-FHD's four warning flags (Ashok et al., 2610.28212), computed from each ExeBench case's own
// source: a test of such a function does not measure the decompiler. Adds fhd_* features in place.
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DATASETS } from "../harness/corpus.ts";
const path = join(DATASETS, "exebench", "manifest.jsonl");
const lines = readFileSync(path, "utf8").split("\n").filter(Boolean);
const counts: Record<string, number> = {};
const out = lines.map((line) => {
  const c = JSON.parse(line);
  const src: string = c.source ?? "";
  const name: string = c.function ?? "";
  const at = src.search(new RegExp(`\\b${name.replace(/[$]/g, "\\$&")}\\s*\\(`));
  // the declaration before the name, without comments, attributes and storage words
  const head = at >= 0
    ? src.slice(0, at).replace(/\/\*[\s\S]*?\*\//g, "").replace(/__attribute__\s*\(\((?:[^()]|\([^()]*\))*\)\)/g, "").replace(/\b(static|inline|__inline__|__inline|extern|register)\b/g, "").trim()
    : "";
  const open = src.indexOf("{", at);
  const body = open >= 0 ? src.slice(open + 1, src.lastIndexOf("}")) : "";
  const bodyLines = body.split("\n").map((l) => l.trim()).filter((l) => l && !l.startsWith("//"));
  const flags = {
    // a function definition that has lost its return type (or more) upstream
    fhd_truncated: at >= 0 && !/[A-Za-z_][\w\s*]*$/.test(head),
    // non-void return type and no return statement
    fhd_no_return: !/(^|\s)void$/.test(head) && head !== "" && !/\breturn\b/.test(body),
    // empty body, a bare return, or at most two lines (a feature only: such a test is easy, not invalid)
    fhd_trivial: bodyLines.length <= 2,
    // a dependency replaced a real type with a {int dummy;} placeholder
    fhd_dummy_udt: /\{\s*int\s+dummy\s*;\s*\}/.test(c.context ?? ""),
  };
  for (const [k, v] of Object.entries(flags)) if (v) counts[k] = (counts[k] ?? 0) + 1;
  c.features = { ...c.features, ...Object.fromEntries(Object.entries(flags).filter(([, v]) => v)) };
  for (const k of Object.keys(flags)) if (!flags[k as keyof typeof flags]) delete c.features[k];
  return JSON.stringify(c);
});
writeFileSync(path, out.join("\n") + "\n");
const any = out.filter((l) => /"fhd_/.test(l)).length;
console.log(`${lines.length} cases; flagged: ${JSON.stringify(counts)}; any flag: ${any} (${((100 * any) / lines.length).toFixed(1)}%)`);
