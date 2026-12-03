// exec.ts's unlace path with one change: globals whose extents overlap share one
// copy of the binary's bytes (common.ts defineGlobals) instead of one copy each.
// Measures how many unlace verdicts depend on exec.ts's copy-per-name rule.
//   bun run measure.ts <ids> unlace-shared <out.jsonl>   (dispatched from measure.ts)
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";
import type { CorpusCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { buildAndRunStrict, defineGlobals, info, type RefResult } from "./common.ts";

export async function unlaceSharedCase(unlace: string, c: CorpusCase, scratch: string, env: Record<string, string>): Promise<RefResult> {
  if (!c.exec || !c.function) return { status: "skipped", detail: "no test" };
  const dir = join(scratch, `exec-${createHash("sha256").update(`${unlace}\0${c.id}`).digest("hex").slice(0, 16)}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const dp = await run([unlace, "decompile-project", c.binary, "-o", join(dir, "u"), "--addr", c.address, "--max-fn-seconds", "60"], { cwd: dir, env, tail: 40 });
  const files = existsSync(join(dir, "u")) ? readdirSync(join(dir, "u")) : [];
  const cFile = files.find((f) => f.endsWith(".c"));
  const hFile = files.find((f) => f.endsWith(".h"));
  if (!dp.ok || !cFile || !hFile) return { status: "skipped", detail: `decompile-project failed:\n${dp.output}` };
  let code = readFileSync(join(dir, "u", cFile), "utf8");
  let header = readFileSync(join(dir, "u", hFile), "utf8");
  const own = code.match(/\/\/ Function: (\S+) @/)?.[1];
  if (!own) return { status: "skipped", detail: "no function in the export" };
  if (/\(error:/.test(code.split("\n").find((l) => l.startsWith("// Function:")) ?? "")) return { status: "skipped", detail: "unlace failed on the function" };
  const rename = (from: string, to: string) => {
    const re = new RegExp(`\\b${from}\\b`, "g");
    code = code.replace(re, to);
    header = header.replace(re, to);
  };
  rename(own, c.function);
  const symbolsOf = c.unstripped ? (await info(c.unstripped)).symbols : [];
  for (const callee of new Set(code.match(/\bsub_[0-9a-f]+\b/g) ?? [])) {
    const addr = parseInt(callee.slice(4), 16);
    const sym = symbolsOf.find((s) => s.func && s.addr === addr);
    if (!sym) return { status: "skipped", detail: `calls ${callee}, which has no name to link against` };
    rename(callee, sym.name);
  }
  const globals = [...new Set(header.match(/\bdat_[0-9a-f]+\b/g) ?? [])].map((g) => ({ name: g, addr: parseInt(g.slice(4), 16) }));
  const defined = await defineGlobals(c, globals);
  if ("skip" in defined) return { status: "skipped", detail: defined.skip };
  writeFileSync(join(dir, "u", hFile), header);
  return buildAndRunStrict(c, dir, code, join(dir, "u"), defined.defs);
}
