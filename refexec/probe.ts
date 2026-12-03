// Which names a prelude already declares (a C library function, a type, a macro),
// so the unit does not declare them again. One compile per batch of new names,
// remembered in cache/declared-<prelude>-<hash of the prelude>.json.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";

const HERE = import.meta.dir;
const INCLUDES: Record<string, string[]> = {
  ida: [join(HERE, "prelude"), process.env.IDA_INCLUDE ?? "/home/cole/.local/share/ida/9.5/include"],
  ghidra: [join(HERE, "prelude")],
};
const memo = new Map<string, Map<string, boolean>>();

function cacheFile(prelude: string) {
  const text = readFileSync(join(HERE, "prelude", `${prelude}.h`), "utf8");
  return join(HERE, "cache", `declared-${prelude}-${createHash("sha256").update(text).digest("hex").slice(0, 12)}.json`);
}

export async function declaredBy(prelude: "ida" | "ghidra", names: string[]): Promise<Set<string>> {
  let known = memo.get(prelude);
  if (!known) {
    known = new Map(existsSync(cacheFile(prelude)) ? Object.entries(JSON.parse(readFileSync(cacheFile(prelude), "utf8")) as Record<string, boolean>) : []);
    memo.set(prelude, known);
  }
  const todo = [...new Set(names)].filter((n) => !known.has(n));
  if (todo.length) {
    mkdirSync(join(HERE, "cache"), { recursive: true });
    const work = mkdtempSync(join(HERE, "cache", "probe-"));
    const head = `#include "${prelude}.h"\n`;
    writeFileSync(join(work, "probe.c"), head + todo.map((n, i) => `void refexec_probe_${i}(void) { (void)sizeof(${n}); }`).join("\n") + "\n");
    const r = await run(["cc", "-fsyntax-only", "-w", ...INCLUDES[prelude]!.flatMap((i) => ["-I", i]), join(work, "probe.c")], { cwd: work, tail: 1_000_000 });
    rmSync(work, { recursive: true, force: true });
    const bad = new Set<number>();
    for (const m of r.output.matchAll(/probe\.c:(\d+):\d+: error/g)) bad.add(Number(m[1]) - 2);
    if (!r.ok && bad.size === 0) throw new Error(`the ${prelude} prelude does not build:\n${r.output}`);
    todo.forEach((n, i) => known.set(n, !bad.has(i)));
    writeFileSync(cacheFile(prelude), JSON.stringify(Object.fromEntries(known)));
  }
  return new Set(names.filter((n) => known.get(n)));
}
