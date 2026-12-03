// Interposition proof on a sample: for each case, the program relinked with the function weak and
// not replaced passes, and with a stub that calls abort() in its place fails.
//   bun verify_interpose.ts <dataset> <n> <scratch>
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";
import { loadDataset } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { runProgram } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/exec.ts";

const [dataset, n, scratch] = process.argv.slice(2);
let x = 777;
const rand = () => (x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296;
const cases = loadDataset(dataset!).map((c) => [rand(), c] as const).sort((a, b) => a[0] - b[0]).slice(0, Number(n)).map(([, c]) => c);
const rows: string[] = [];
let ok = 0;
for (const c of cases) {
  const dir = join(scratch!, c.id.replaceAll("/", "_"));
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const weak = await runProgram(c as any, join(dir, "weak"), []);
  writeFileSync(join(dir, "stub.c"), `void ${c.function}(void) { __builtin_abort(); }\n`);
  await run(["cc", "-c", "-fPIC", "-w", join(dir, "stub.c"), "-o", join(dir, "stub.o")], { cwd: dir });
  const stub = await runProgram(c as any, join(dir, "stub"), [join(dir, "stub.o")]);
  // The stripped program reaches the function: a call or jump to its address, or its address loaded.
  const dis = await run(["objdump", "-d", "--no-show-raw-insn", c.binary], { cwd: dir, tail: 10_000_000 });
  const addr = parseInt(c.address, 16).toString(16);
  const refs = dis.output.split("\n").filter((l) => new RegExp(`\\b(call|jmp|lea)\\S*\\s+(0x)?${addr}\\b`).test(l) && !l.startsWith(`    ${addr}:`)).length;
  const good = weak.status === "pass" && stub.status === "fail";
  if (good) ok++;
  rows.push(`${c.id}\tweak=${weak.status}\tstub=${stub.status}\trefs_in_stripped=${refs}\t${stub.detail.split("\n")[0]}`);
  rmSync(dir, { recursive: true, force: true });
}
console.log(rows.join("\n"));
console.log(`${ok}/${cases.length}: weak-only relink passes and the abort stub fails`);
