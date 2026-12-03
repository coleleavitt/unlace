// IDA 9.5's pseudocode through the program-test oracle (exec.ts runProgram): the
// refexec IDA fix-ups (ida.ts), but callees and globals become aliases of the
// program's own symbols, as exec.ts's programTest does for unlace.
//   bun torture_ida.ts <ids file> <out.jsonl> [jobs]
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";
import { caseById } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { runProgram } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/exec.ts";
import { C_KEYWORDS, errorClass, globalBytes, maskLiterals } from "/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/common.ts";
import { ownNames } from "/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/csyntax.ts";
import { idaNames, type IdaName, vectorCasts, vectorMembers } from "/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/ida.ts";
import { declaredBy } from "/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/probe.ts";

const PRELUDE = "/home/cole/RustProjects/active/unlace-theseus/.theseus/refexec/prelude";
const IDA_INCLUDE = "/home/cole/.local/share/ida/9.5/include";
const UNIT_CFLAGS = ["-fpermissive", "-Werror=implicit-function-declaration", "-Wno-int-conversion", "-Wno-incompatible-pointer-types", "-Wno-unused-value", "-Wno-overflow", "-Wno-multichar", "-ffp-contract=off"];

/** The type Hex-Rays gives a data item that has no type of its own, from its flags (refexec ida.ts). */
function declFromFlags(n: IdaName): string {
  const isData = (n.flags & 0x600) === 0x400;
  const dt = (n.flags >>> 28) & 0xf;
  const [elem, size] = !isData
    ? ["_UNKNOWN", 1]
    : (({ 0: ["_BYTE", 1], 1: ["_WORD", 2], 2: ["_DWORD", 4], 3: ["_QWORD", 8], 4: ["_TBYTE", 10], 5: ["char", 1], 7: ["__int128", 16], 8: ["float", 4], 9: ["double", 8], 14: ["__m256i", 32] } as Record<number, [string, number]>)[dt] ?? ["_UNKNOWN", 1]);
  const count = Math.floor(n.size / size);
  return dt === 5 && isData ? `${elem} ${n.name}[${n.size}]` : count > 1 ? `${elem} ${n.name}[${count}]` : `${elem} ${n.name}`;
}

async function writableSegments(binary: string) {
  const r = await run(["readelf", "-lW", binary], { cwd: "/tmp", tail: 100_000 });
  return r.output.split("\n").map((l) => l.match(/^\s*LOAD\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+0x[0-9a-f]+\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+(.*?)\s+0x/)).filter((m): m is RegExpMatchArray => !!m && m[3]!.includes("W")).map((m) => ({ vaddr: parseInt(m[1]!, 16), memsz: parseInt(m[2]!, 16) }));
}

async function sized(binary: string) {
  const r = await run(["nm", "-S", "--defined-only", "-n", binary], { cwd: "/tmp", tail: 1_000_000 });
  return r.output.split("\n").map((l) => l.match(/^([0-9a-f]+)\s+(?:([0-9a-f]+)\s+)?\w\s+(\S+)$/)).filter((m): m is RegExpMatchArray => !!m).map((m) => ({ addr: parseInt(m[1]!, 16), size: m[2] ? parseInt(m[2], 16) : 0, name: m[3]! }));
}
async function objSyms(object: string) {
  const sh = await run(["readelf", "-SW", object], { cwd: "/tmp", tail: 100_000 });
  const sections = new Map<string, string>();
  for (const l of sh.output.split("\n")) { const m = l.match(/^\s*\[\s*(\d+)\]\s+(\S+)/); if (m && m[1] !== "0") sections.set(m[1]!, m[2]!); }
  const st = await run(["readelf", "-sW", object], { cwd: "/tmp", tail: 1_000_000 });
  const out = new Map<string, { section: string; value: number }>();
  for (const l of st.output.split("\n")) {
    const m = l.match(/^\s*\d+:\s+([0-9a-f]+)\s+(?:0x[0-9a-f]+|\d+)\s+(?:FUNC|OBJECT|NOTYPE)\s+\w+\s+\w+\s+(\d+)\s+(\S+)$/);
    if (m && sections.has(m[2]!)) out.set(m[3]!, { section: sections.get(m[2]!)!, value: parseInt(m[1]!, 16) });
  }
  return out;
}

async function idaProgramCase(c: any, scratch: string) {
  const text: string | undefined = c.refs?.ida && existsSync(c.refs.ida) ? JSON.parse(readFileSync(c.refs.ida, "utf8"))[c.address] : undefined;
  if (!text || /^\/\/ (decompile failed|error)/.test(text)) return { status: "no_output", detail: text ?? "no IDA output" };
  const dir = join(scratch, `ida-${createHash("sha256").update(c.id).digest("hex").slice(0, 16)}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const { masked, restore } = maskLiterals(text);
  let code = masked.replace(/@<[^>]*>/g, "").replace(/__spoils<[^>]*>/g, "");
  const { fn, declared } = ownNames(code);
  if (!fn) return { status: "skipped", detail: "no function name in IDA's output" };
  const used = new Set<string>();
  for (const m of code.matchAll(/(\.|->)?\s*\b([A-Za-z_]\w*)\b/g)) {
    const n = m[2]!;
    if (m[1] || C_KEYWORDS.has(n) || declared.has(n) || n === fn || /^LABEL_\d+$/.test(n)) continue;
    used.add(n);
  }
  const known = await declaredBy("ida", [...used]);
  const unknown = [...used].filter((n) => !known.has(n));
  const names: Map<string, IdaName> = unknown.length ? await idaNames(c, unknown) : new Map();
  const exe = c.unstripped;
  const [symbols, inObject, segments] = await Promise.all([sized(exe), objSyms(c.exec.object), writableSegments(exe)]);
  const decls: string[] = [];
  const objcopy: string[] = [];
  const data: string[] = [];
  const place = (addr: number) => {
    const covering = symbols.filter((s) => s.addr <= addr && addr < s.addr + Math.max(s.size, 1) && inObject.has(s.name));
    const sym = covering.find((s) => s.addr === addr) ?? covering[0];
    if (!sym) return undefined;
    const at = inObject.get(sym.name)!;
    return `${at.section}:0x${(at.value + addr - sym.addr).toString(16)}`;
  };
  let selfRef = false;
  for (const n of unknown) {
    const e = names.get(n);
    if (!e) continue;
    if (e.segment === "extern") { decls.push(`${e.isFunc ? "" : "extern "}${e.decl || `__int64 ${n}(...)`};`); continue; }
    if (e.isFunc && e.ea === parseInt(c.address, 16)) { selfRef = true; continue; }
    const at = place(e.ea);
    if (e.isFunc) {
      if (!at) return { status: "skipped", detail: `calls ${n}, which no symbol of the program covers` };
      decls.push(`${e.decl || `__int64 ${n}(...)`};`);
      objcopy.push("--add-symbol", `${n}=${at},global,function`);
    } else {
      decls.push(`extern ${e.decl || declFromFlags(e)};`);
      if (at) { objcopy.push("--add-symbol", `${n}=${at},global,object`); continue; }
      const b = await globalBytes(exe, e.ea);
      if (!b) return { status: "skipped", detail: `${n} is outside the image` };
      if (b.relocated) return { status: "skipped", detail: `${n} holds a relocated pointer` };
      if (segments.some((s) => e.ea >= s.vaddr && e.ea < s.vaddr + s.memsz)) return { status: "skipped", detail: `${n} is writable data no symbol covers` };
      data.push(`__attribute__((aligned(16))) unsigned char ${n}[${b.bytes.length}] __asm__("${n}") = {${[...b.bytes].join(",")}};`);
    }
  }
  code = code.replace(new RegExp(`\\b${fn}\\b`, "g"), c.function);
  const members = vectorMembers(code);
  const casts = vectorCasts(members.code);
  code = casts.code;
  const inHeaders = await declaredBy("ida", [c.function]);
  const hidden = [c.function].filter((n) => inHeaders.has(n));
  const unit = [...hidden.map((n) => `#define ${n} refexec_hidden_${n}`), `#include "ida.h"`, "typedef __builtin_va_list gcc_va_list; /* IDA's names for the x86-64 va_list and its element (gcc.til) */", "typedef __typeof__((*(gcc_va_list *)0)[0]) __va_list_tag;", ...hidden.map((n) => `#undef ${n}`), ...decls, "", restore(code)].join("\n");
  writeFileSync(join(dir, "unit.c"), unit);
  writeFileSync(join(dir, "data.c"), data.join("\n") + "\n");
  const cu = await run(["cc", "-c", "-O0", "-fno-strict-aliasing", "-fPIC", ...UNIT_CFLAGS, "-I", PRELUDE, "-I", IDA_INCLUDE, join(dir, "unit.c"), "-o", join(dir, "u.o")], { cwd: dir, tail: 2000 });
  if (!cu.ok) {
    const errors = cu.output.split("\n").flatMap((l, i, all) => (/\berror:/.test(l) ? all.slice(i, i + 3) : []));
    return { status: "build_error", detail: errors.join("\n"), errorClass: errorClass(errors.join("\n")), dir };
  }
  const cd = await run(["cc", "-c", "-w", "-fPIC", join(dir, "data.c"), "-o", join(dir, "data.o")], { cwd: dir, tail: 30 });
  if (!cd.ok) return { status: "skipped", detail: `the data does not build:\n${cd.output}`, dir };
  const r = await runProgram(c, dir, [join(dir, "u.o"), join(dir, "data.o")], objcopy);
  if (r.status === "pass") rmSync(dir, { recursive: true, force: true });
  return { ...r, dir, fixups: { vectorMembers: members.count, vectorCasts: casts.count, aliases: objcopy.length / 2, copies: data.length, selfRef: selfRef ? 1 : 0 } };
}

const [idsFile, out, jobs = "4"] = process.argv.slice(2);
const scratch = process.env.SCRATCH ?? "/tmp/theseus-torture-ida";
const done = new Set(existsSync(out!) ? readFileSync(out!, "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l).id) : []);
const ids = readFileSync(idsFile!, "utf8").split("\n").filter((id) => id && !done.has(id));
let next = 0;
let finished = 0;
await Promise.all(Array.from({ length: Number(jobs) }, async () => {
  while (next < ids.length) {
    const id = ids[next++]!;
    const c = caseById(id);
    if (!c) continue;
    const t0 = Date.now();
    let r: any;
    try { r = await idaProgramCase(c, scratch); } catch (e) { r = { status: "harness_error", detail: String(e instanceof Error ? e.stack : e) }; }
    appendFileSync(out!, JSON.stringify({ id, compiler: c.compiler, opt: c.opt, status: r.status, errorClass: r.errorClass, detail: String(r.detail).slice(0, 1500), dir: r.dir, fixups: r.fixups, ms: Date.now() - t0 }) + "\n");
    if (++finished % 25 === 0) console.error(`ida: ${finished}/${ids.length}`);
  }
}));
