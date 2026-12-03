// Ghidra 12.1's C for one case, made a compilable unit and run against the
// case's own test harness (see common.ts for the build, the same as exec.ts's).
//
// The function body is never edited by hand. The fix-ups, the same for every case:
// - the unit includes prelude/ghidra.h (gen_ghidra_h.ts): the C library headers,
//   Ghidra's type names and its pseudo-ops (CONCAT44, SUB168, ZEXT816, CARRY4, ...);
// - the function takes its source name;
// - Ghidra's pieces of a variable, `x._4_4_`, become the same bytes of x;
// - `in_FS_OFFSET`, which Ghidra declares as an uninitialized local, holds the FS base;
// - every other name the code uses and the prelude does not declare is looked up in
//   Ghidra's own view (DumpGhidraNames.java, run by ghidra_names.ts): a function in the
//   binary is renamed to its source name from the unstripped binary's symbols and
//   declared with the signature Ghidra decompiles it to; an import with its prototype;
//   a global with the type its access has in the C, defined from the binary's bytes.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import type { CorpusCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import { buildAndRun, C_KEYWORDS, defineGlobals, info, maskLiterals, type RefResult } from "./common.ts";
import { exprStart, isRvalue, ownNames } from "./csyntax.ts";
import { GHIDRA_NAMES, programName } from "./ghidra_names.ts";
import { declaredBy } from "./probe.ts";

const PRELUDE = join(import.meta.dir, "prelude");

interface GhidraNames {
  base: number;
  globals: Map<string, { addr: number; size: number; decl: string; access: number; accessDecl: string }>;
  functions: Map<string, { addr: number; external: boolean; sig: string }>;
}

function readNames(c: CorpusCase): GhidraNames | null {
  const path = join(GHIDRA_NAMES, `${programName(c)}.ghidra-names.tsv`);
  if (!existsSync(path)) return null;
  const text = readFileSync(path, "utf8");
  if (!text.endsWith("END\n")) return null;
  const out: GhidraNames = { base: 0, globals: new Map(), functions: new Map() };
  for (const line of text.split("\n")) {
    const f = line.split("\t");
    if (f[0] === "B") out.base = parseInt(f[1]!, 16);
    else if (f[0] === "G" && f[2]) out.globals.set(f[1]!, { addr: parseInt(f[2], 16), size: Number(f[3]), decl: f[4]!, access: Number(f[5] || 0), accessDecl: f[6] ?? "" });
    else if (f[0] === "F") out.functions.set(f[1]!, { addr: parseInt(f[2]!, 16), external: f[3] === "1", sig: f.slice(4).join("\t") });
  }
  return out;
}

/** The type name for an n-byte piece: the prelude's unaligned unsigned types. */
const PIECE_TYPES: Record<number, string> = { 1: "uint8_t", 2: "refexec_u16", 4: "refexec_u32", 8: "refexec_u64", 16: "refexec_u128" };

/**
 * Ghidra prints bytes off..off+n of a variable as `x._off_n_`. A piece of 1, 2, 4, 8
 * or 16 bytes of a variable becomes those bytes viewed through a pointer (it can be
 * assigned); any other piece is read as a copy and assigned with REFEXEC_SETPIECE.
 */
export function pieces(code: string): { code: string; count: number } {
  const re = /\.\s*_(\d+)_(\d+)_\b/;
  let count = 0;
  for (;;) {
    const m = re.exec(code);
    if (!m) break;
    count++;
    const start = exprStart(code, m.index);
    const x = code.slice(start, m.index).trim();
    const off = Number(m[1]);
    const n = Number(m[2]);
    const t = PIECE_TYPES[n];
    let after = m.index + m[0].length;
    let repl: string;
    if (t && !isRvalue(x)) repl = `(*(${t} *)((char *)&(${x}) + ${off}))`;
    else if (/^\s*=(?!=)/.test(code.slice(after))) {
      // An assignment to a piece no pointer can view: copy the value's low bytes in.
      const from = code.indexOf("=", after) + 1;
      let end = from;
      for (let depth = 0; end < code.length; end++) {
        const ch = code[end];
        if (ch === "(" || ch === "[") depth++;
        else if (ch === ")" || ch === "]") depth--;
        else if (ch === ";" && depth === 0) break;
      }
      repl = `REFEXEC_SETPIECE(${x}, ${off}, ${n}, ${code.slice(from, end).trim()})`;
      after = end;
    } else repl = isRvalue(x) ? `({ __auto_type _v = (${x}); REFEXEC_PIECE(_v, ${off}, ${n}); })` : `REFEXEC_PIECE(${x}, ${off}, ${n})`;
    code = code.slice(0, start) + repl + code.slice(after);
  }
  return { code, count };
}

export async function ghidraCase(c: CorpusCase, scratch: string): Promise<RefResult> {
  if (!c.exec || !c.function) return { status: "skipped", detail: "no test" };
  const refPath = c.refs?.ghidra;
  const text: string | undefined = refPath && existsSync(refPath) ? JSON.parse(readFileSync(refPath, "utf8"))[c.address] : undefined;
  if (!text || /^\/\/ (decompile failed|no function|error)/.test(text)) return { status: "no_output", detail: text ?? "no Ghidra output" };
  const names = readNames(c);
  if (!names) throw new Error(`no Ghidra names map for ${c.id}: run ghidra_names.ts on the sample first`);
  const dir = join(scratch, `ghidra-${createHash("sha256").update(c.id).digest("hex").slice(0, 16)}`);
  rmSync(dir, { recursive: true, force: true });

  const { masked, restore } = maskLiterals(text);
  let code = masked;
  const { fn, declared } = ownNames(code);
  if (!fn) return { status: "skipped", detail: "no function name in Ghidra's output" };

  // Ghidra's addresses are the binary's plus the image base it loads a PIE at.
  const elf = await info(c.binary);
  const delta = names.base - Math.min(...elf.segments.map((s) => s.vaddr));

  const used = new Set<string>();
  for (const m of code.matchAll(/(\.|->)?\s*\b([A-Za-z_]\w*)\b/g)) {
    const n = m[2]!;
    if (m[1] || C_KEYWORDS.has(n) || declared.has(n) || n === fn) continue;
    used.add(n);
  }
  const known = await declaredBy("ghidra", [...used]);
  const renames = new Map<string, string>([[fn, c.function]]);
  const decls: string[] = [];
  const globals: { name: string; addr: number }[] = [];
  const symbols = c.unstripped ? (await info(c.unstripped)).symbols : [];
  for (const n of used) {
    if (known.has(n)) continue;
    const f = names.functions.get(n);
    const g = names.globals.get(n);
    if (f && !f.external) {
      const sym = symbols.find((s) => s.func && s.addr === f.addr - delta);
      if (!sym) return { status: "skipped", detail: `calls ${n}, which has no name to link against` };
      renames.set(n, sym.name);
      decls.push(f.sig ? f.sig.replace(new RegExp(`\\b${n}\\b`), sym.name).replace(/;?\s*$/, ";") : `long ${sym.name}(...);`);
    } else if (f) {
      decls.push(f.sig ? f.sig.replace(/;?\s*$/, ";") : `long ${n}(...);`);
    } else if (g) {
      globals.push({ name: n, addr: g.addr - delta });
      const decl = g.access && g.access !== g.size && g.accessDecl ? g.accessDecl : g.decl;
      // A string Ghidra types as one `undefined` byte but subscripts in the C is an array.
      const subscripted = /^[\w\s]+$/.test(decl) && new RegExp(`\\b${n}\\s*\\[`).test(code);
      decls.push(`extern ${decl}${subscripted ? "[]" : ""};`);
    }
  }
  const defined = await defineGlobals(c, globals);
  if ("skip" in defined) return { status: "skipped", detail: defined.skip };
  for (const [from, to] of renames) code = code.replace(new RegExp(`\\b${from}\\b`, "g"), to);
  // Ghidra declares the FS segment base as an uninitialized local; give it its value.
  const fs = /^(\s*long\s+in_FS_OFFSET)\s*;/m;
  const fsBase = fs.test(code);
  code = code.replace(fs, "$1 = refexec_fs_base();");
  const p = pieces(code);
  code = p.code;

  const ownNamesDefined = [...new Set(renames.values())];
  const inHeaders = await declaredBy("ghidra", ownNamesDefined.filter((n) => !C_KEYWORDS.has(n)));
  const hidden = ownNamesDefined.filter((n) => inHeaders.has(n));
  const unit = [
    ...hidden.map((n) => `#define ${n} refexec_hidden_${n}`),
    `#include "ghidra.h"`,
    ...hidden.map((n) => `#undef ${n}`),
    ...decls,
    "",
    restore(code),
  ].join("\n");
  const r = await buildAndRun(c, dir, unit, defined.defs, { includes: [PRELUDE] });
  return { ...r, fixups: { pieces: p.count, fsBase: Number(fsBase), callees: renames.size - 1, globals: globals.length } };
}
