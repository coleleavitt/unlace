// One case through the IDA path: bun run one.ts <case id> [ida|ghidra]
import { caseById } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { idaCase } from "./ida.ts";
const [id, which = "ida"] = process.argv.slice(2);
const c = caseById(id!);
if (!c) throw new Error(`no case ${id}`);
const scratch = process.env.REFEXEC_SCRATCH ?? "/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/scratch";
const r = which === "ida" ? await idaCase(c, scratch) : await (await import("./ghidra.ts")).ghidraCase(c, scratch);
console.log(JSON.stringify(r, null, 1));
