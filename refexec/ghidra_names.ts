// Ghidra's names maps for a sample, in one analyzeHeadless run over every binary:
//   bun run ghidra_names.ts <ids file>
// writes cache/ghidra-names/<dataset>__<binary>.ghidra-names.tsv (DumpGhidraNames.java).
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";
import { caseById, type CorpusCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";

const HERE = import.meta.dir;
const HEADLESS = process.env.GHIDRA_HEADLESS ?? "/usr/share/ghidra/support/analyzeHeadless";
export const GHIDRA_NAMES = join(HERE, "cache", "ghidra-names");

export function programName(c: CorpusCase): string {
  return `${c.dataset}__${basename(c.binary)}`;
}

if (import.meta.main) {
  const ids = readFileSync(process.argv[2]!, "utf8").split("\n").filter(Boolean);
  mkdirSync(GHIDRA_NAMES, { recursive: true });
  // Ghidra refuses project paths with a dot-prefixed element, so the project lives under /tmp.
  const work = mkdtempSync(join("/tmp", "refexec-ghidra-"));
  mkdirSync(join(work, "in"));
  mkdirSync(join(work, "meta"));
  mkdirSync(join(work, "proj"));
  let todo = 0;
  for (const id of ids) {
    const c = caseById(id);
    if (!c?.refs?.ghidra || !existsSync(c.refs.ghidra)) continue;
    const name = programName(c);
    if (existsSync(join(GHIDRA_NAMES, `${name}.ghidra-names.tsv`)) || existsSync(join(work, "in", name))) continue;
    const refs = JSON.parse(readFileSync(c.refs.ghidra, "utf8")) as Record<string, string>;
    const addrsFile = c.refs.ghidra.replace(/\.ghidra\.json$/, ".addrs");
    const addrs = existsSync(addrsFile) ? readFileSync(addrsFile, "utf8") : Object.keys(refs).join("\n") + "\n";
    const names = new Set<string>();
    for (const text of Object.values(refs)) for (const m of text.matchAll(/\b[A-Za-z_]\w*\b/g)) names.add(m[0]);
    symlinkSync(c.binary, join(work, "in", name));
    writeFileSync(join(work, "meta", `${name}.addrs`), addrs);
    writeFileSync(join(work, "meta", `${name}.names`), [...names].join("\n") + "\n");
    todo++;
  }
  console.error(`ghidra: ${todo} programs`);
  if (todo) {
    const r = await run(
      ["timeout", "14400", HEADLESS, join(work, "proj"), "p", "-import", join(work, "in"), "-recursive", "-scriptPath", HERE, "-postScript", "DumpGhidraNames.java", join(work, "meta"), GHIDRA_NAMES, "-deleteProject", "-max-cpu", process.env.GHIDRA_CPUS ?? "4"],
      { cwd: work, tail: 40 },
    );
    console.error(r.output);
  }
  rmSync(work, { recursive: true, force: true });
}
