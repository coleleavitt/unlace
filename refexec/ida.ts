// IDA 9.5's pseudocode for one case, made a compilable unit and run against
// the case's own test harness (see common.ts for the build, the same as
// exec.ts's for unlace).
//
// The function body is never edited by hand. The fix-ups, the same for every case:
// - the unit includes prelude/ida.h: the C library headers, Hex-Rays' defs.h, and
//   C versions of what defs.h leaves to C++ or Hex-Rays prints without defining;
// - calling-convention annotations (`@<reg>`, `__spoils<...>`) are dropped;
// - the function takes its source name;
// - Hex-Rays' MSVC-style vector members (`x.m128_f32[i]`, `p->m128i_i64[0]`) become
//   the same bytes viewed as an array (see `vectorMembers`), and its casts of scalars
//   to vector types become REFEXEC_VCAST (see `vectorCasts`);
// - every other name the code uses and the prelude does not declare is looked up in
//   IDA's own database (ida_names.idc): a function in the binary is renamed to its
//   source name from the unstripped binary's symbols and declared with IDA's type;
//   a global is declared with IDA's type and defined from the binary's bytes
//   (common.ts defineGlobals).
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync, copyFileSync } from "node:fs";
import { basename, join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";
import type { CorpusCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { buildAndRun, C_KEYWORDS, defineGlobals, info, maskLiterals, type RefResult } from "./common.ts";
import { exprStart, isRvalue, ownNames, unaryEnd } from "./csyntax.ts";
import { declaredBy } from "./probe.ts";

const HERE = import.meta.dir;
const IDA_INCLUDE = process.env.IDA_INCLUDE ?? "/home/cole/.local/share/ida/9.5/include";
const PRELUDE = join(HERE, "prelude");

export interface IdaName {
  name: string;
  ea: number;
  size: number;
  flags: number;
  segment: string;
  isFunc: boolean;
  decl: string;
}

/** IDA's database answer for each name: address, item, segment and type (ida_names.idc). */
export async function idaNames(c: CorpusCase, names: string[]): Promise<Map<string, IdaName>> {
  const addrsFile = c.refs!.ida!.replace(/\.ida\.json$/, ".addrs");
  const addrs = existsSync(addrsFile) ? readFileSync(addrsFile, "utf8").split("\n").filter(Boolean) : [c.address];
  const input = [...addrs.map((a) => `F ${a.replace(/^0x/, "")}`), ...names.map((n) => `N ${n}`)].join("\n") + "\n";
  const cacheDir = join(HERE, "cache", "ida-names");
  mkdirSync(cacheDir, { recursive: true });
  const key = createHash("sha256").update(`${c.binary}\0${input}`).digest("hex").slice(0, 20);
  const cached = join(cacheDir, `${key}.tsv`);
  if (!existsSync(cached)) {
    const work = mkdtempSync(join(HERE, "cache", "ida-work-"));
    try {
      copyFileSync(c.binary, join(work, basename(c.binary)));
      writeFileSync(join(work, "in.txt"), input);
      await run(["timeout", "600", "idat", "-A", `-S${join(HERE, "ida_names.idc")} ${join(work, "in.txt")} ${join(work, "out.tsv")}`, `-L${join(work, "ida.log")}`, join(work, basename(c.binary))], {
        cwd: work,
        env: { TVHEADLESS: "1" },
      });
      if (!existsSync(join(work, "out.tsv")) || !readFileSync(join(work, "out.tsv"), "utf8").endsWith("END\n")) throw new Error(`idat produced no names map for ${c.id}: ${existsSync(join(work, "ida.log")) ? readFileSync(join(work, "ida.log"), "utf8").slice(-2000) : ""}`);
      copyFileSync(join(work, "out.tsv"), cached);
    } finally {
      rmSync(work, { recursive: true, force: true });
    }
  }
  const out = new Map<string, IdaName>();
  for (const line of readFileSync(cached, "utf8").split("\n")) {
    const f = line.split("\t");
    if (f.length < 7) continue;
    out.set(f[0]!, { name: f[0]!, ea: parseInt(f[1]!, 16), size: Number(f[2]), flags: parseInt(f[3]!, 16) >>> 0, segment: f[4]!, isFunc: f[5] === "1", decl: f.slice(6).join("\t") });
  }
  return out;
}

/** The type Hex-Rays gives a data item that has no type of its own, from its flags. */
function declFromFlags(n: IdaName): string {
  const isData = (n.flags & 0x600) === 0x400;
  const dt = (n.flags >>> 28) & 0xf;
  const [elem, size] = !isData
    ? ["_UNKNOWN", 1]
    : (({ 0: ["_BYTE", 1], 1: ["_WORD", 2], 2: ["_DWORD", 4], 3: ["_QWORD", 8], 4: ["_TBYTE", 10], 5: ["char", 1], 7: ["__int128", 16], 8: ["float", 4], 9: ["double", 8], 14: ["__m256i", 32] } as Record<number, [string, number]>)[dt] ?? ["_UNKNOWN", 1]);
  const count = Math.floor(n.size / size);
  return dt === 5 && isData ? `${elem} ${n.name}[${n.size}]` : count > 1 ? `${elem} ${n.name}[${count}]` : `${elem} ${n.name}`;
}

/** A declaration's name replaced: IDA prints `int __fastcall sub_1189(int)`, the unit needs `is_prime`. */
function renameDecl(decl: string, from: string, to: string): string {
  return decl.replace(new RegExp(`\\b${from}\\b`), to);
}

/**
 * Hex-Rays prints vector registers as MSVC's __m128 unions: `x.m128_f32[1]`,
 * `p->m128i_i64[0]`, and the member alone for its first element (`v = x.m128d_f64`)
 * or, under a pointer cast, for its address (`*(double *)x.m128_u64`). GCC's vector
 * types have no members, so each access becomes the same bytes viewed as an array
 * of the member's element type: an lvalue for variables, a copy for call results.
 */
export function vectorMembers(code: string): { code: string; count: number } {
  const re = /(\.|->)\s*(m(64|128|256)[di]?_([fiu])(8|16|32|64|128))\b/;
  let count = 0;
  for (;;) {
    const m = re.exec(code);
    if (!m) break;
    count++;
    const dot = m.index;
    const after = dot + m[0].length;
    const start = exprStart(code, dot);
    const x = code.slice(start, dot).trim();
    const bits = Number(m[5]);
    const elem = m[4] === "f" ? (bits === 32 ? "float" : "double") : `${m[4] === "u" ? "uint" : "int"}${bits}`;
    const n = Number(m[3]) / bits;
    const view =
      m[1] === "->"
        ? `(*(${elem} (*)[${n}])(${x}))`
        : isRvalue(x)
          ? `(((union { __typeof__(${x}) v; ${elem} a[${n}]; }){ .v = (${x}) }).a)`
          : `(*(${elem} (*)[${n}])&(${x}))`;
    const before = code.slice(0, start);
    const whole = /^\s*\[/.test(code.slice(after)) || /\*\s*\)\s*$/.test(before);
    code = before + (whole ? view : `${view}[0]`) + code.slice(after);
  }
  return { code, count };
}

/**
 * Hex-Rays casts scalars of any size to vector types (`(__m128)*a1` for a 4-byte
 * load into the low lane, `(__m128i)-1LL`); GCC only casts between types of the same
 * size. Each such cast becomes REFEXEC_VCAST (prelude/ida.h): the operand's bytes in
 * the low lanes, the rest filled with its sign for a signed integer, else zeros.
 */
export function vectorCasts(code: string): { code: string; count: number } {
  const re = /\(\s*(__m128[di]?|__m256[di]?|__m64)\s*\)/g;
  let count = 0;
  for (let m = re.exec(code); m; m = re.exec(code)) {
    const end = unaryEnd(code, m.index + m[0].length);
    const operand = code.slice(m.index + m[0].length, end);
    if (!operand.trim()) continue;
    const repl = `REFEXEC_VCAST(${m[1]}, ${operand})`;
    code = code.slice(0, m.index) + repl + code.slice(end);
    re.lastIndex = m.index + "REFEXEC_VCAST(".length;
    count++;
  }
  return { code, count };
}

export async function idaCase(c: CorpusCase, scratch: string): Promise<RefResult> {
  if (!c.exec || !c.function) return { status: "skipped", detail: "no test" };
  const refPath = c.refs?.ida;
  const text: string | undefined = refPath && existsSync(refPath) ? JSON.parse(readFileSync(refPath, "utf8"))[c.address] : undefined;
  if (!text || /^\/\/ (decompile failed|error)/.test(text)) return { status: "no_output", detail: text ?? "no IDA output" };
  const dir = join(scratch, `ida-${createHash("sha256").update(c.id).digest("hex").slice(0, 16)}`);
  rmSync(dir, { recursive: true, force: true });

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
  const names = unknown.length ? await idaNames(c, unknown) : new Map<string, IdaName>();

  const renames = new Map<string, string>([[fn, c.function]]);
  const decls: string[] = [];
  const globals: { name: string; addr: number }[] = [];
  const symbols = c.unstripped ? (await info(c.unstripped)).symbols : [];
  for (const n of unknown) {
    const e = names.get(n);
    if (!e) continue;
    if (e.isFunc && e.segment !== "extern") {
      const sym = symbols.find((s) => s.func && s.addr === e.ea);
      if (!sym) return { status: "skipped", detail: `calls ${n}, which has no name to link against` };
      renames.set(n, sym.name);
      decls.push(`${e.decl ? renameDecl(e.decl, n, sym.name) : `__int64 ${sym.name}(...)`};`);
    } else if (e.segment === "extern") {
      // An import IDA has no type for gets the declaration that accepts any call.
      decls.push(`${e.isFunc ? "" : "extern "}${e.decl || `__int64 ${n}(...)`};`);
    } else {
      globals.push({ name: n, addr: e.ea });
      decls.push(`extern ${e.decl || declFromFlags(e)};`);
    }
  }
  const defined = await defineGlobals(c, globals);
  if ("skip" in defined) return { status: "skipped", detail: defined.skip };
  for (const [from, to] of renames) code = code.replace(new RegExp(`\\b${from}\\b`, "g"), to);
  const members = vectorMembers(code);
  const casts = vectorCasts(members.code);
  code = casts.code;

  // A name the unit defines that a header also declares (a function called `strcpy`, a helper
  // called `index`) hides the header's declaration.
  const ownNamesDefined = [...new Set(renames.values())];
  const inHeaders = await declaredBy("ida", ownNamesDefined.filter((n) => !C_KEYWORDS.has(n)));
  const hidden = ownNamesDefined.filter((n) => inHeaders.has(n));
  const unit = [
    ...hidden.map((n) => `#define ${n} refexec_hidden_${n}`),
    `#include "ida.h"`,
    ...hidden.map((n) => `#undef ${n}`),
    ...decls,
    "",
    restore(code),
  ].join("\n");
  const r = await buildAndRun(c, dir, unit, defined.defs, { includes: [PRELUDE, IDA_INCLUDE] });
  return { ...r, fixups: { vectorMembers: members.count, vectorCasts: casts.count, callees: renames.size - 1, globals: globals.length } };
}
