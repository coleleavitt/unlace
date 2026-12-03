// Run one decompiler's output on every case of a sample through the test oracle.
//   bun run measure.ts <ids file> <unlace|unlace-shared|ida|ghidra> <out.jsonl> [jobs=8]
// Appends one JSON line per case; ids already in <out.jsonl> are not run again.
// Run with cwd /home/cole/RustProjects/active/unlace-theseus so exec.ts resolves its `theseus` import.
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { caseById } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { execCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/exec.ts";
import { idaCase } from "./ida.ts";
import { ghidraCase } from "./ghidra.ts";
import { unlaceSharedCase } from "./unlace_shared.ts";

const [idsFile, which, out, jobs = "8"] = process.argv.slice(2);
if (!idsFile || !which || !out) throw new Error("usage: measure.ts <ids> <unlace|ida|ghidra> <out.jsonl> [jobs]");
const UNLACE = process.env.UNLACE ?? "/home/cole/RustProjects/active/unlace-theseus/.theseus/cache/main/release/unlace";
const env = { UNLACE_SPECS: process.env.UNLACE_SPECS ?? "/home/cole/RustProjects/active/unlace-theseus/specs" };
const scratch = process.env.REFEXEC_SCRATCH ?? `/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/scratch/${which}`;

const done = new Set(existsSync(out) ? readFileSync(out, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l).id as string) : []);
const ids = readFileSync(idsFile, "utf8").split("\n").filter((id) => id && !done.has(id));
let next = 0;
let finished = 0;
async function worker() {
  while (next < ids.length) {
    const id = ids[next++]!;
    const c = caseById(id);
    if (!c) continue;
    const t0 = performance.now();
    let r: { status: string; detail: string; errorClass?: string; dir?: string; fixups?: Record<string, number> };
    try {
      r =
        which === "unlace"
          ? await execCase(UNLACE, c, scratch, env)
          : which === "unlace-shared"
            ? await unlaceSharedCase(UNLACE, c, scratch, env)
            : which === "ida"
              ? await idaCase(c, scratch)
              : await ghidraCase(c, scratch);
    } catch (e) {
      r = { status: "harness_error", detail: String(e instanceof Error ? e.stack : e) };
    }
    const row = { id, dataset: c.dataset, compiler: c.compiler, opt: c.opt, status: r.status, errorClass: r.errorClass, detail: r.detail.slice(0, 1500), dir: r.dir, fixups: r.fixups, seconds: Math.round((performance.now() - t0) / 100) / 10 };
    appendFileSync(out, JSON.stringify(row) + "\n");
    if (++finished % 25 === 0) console.error(`${which}: ${finished}/${ids.length}`);
  }
}
await Promise.all(Array.from({ length: Number(jobs) }, worker));
