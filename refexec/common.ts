// What the IDA and Ghidra paths share with theseus/harness/exec.ts: reading the
// binary (segments, relocations, symbols), a global's bytes, the error class, and
// the build-and-run steps. exec.ts keeps these private, so they are repeated here
// with the same rules; the unlace path itself runs through exec.ts's execCase.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "/home/cole/RustProjects/active/unlace-theseus/node_modules/theseus/src/index.ts";
import type { CorpusCase } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/corpus.ts";
import type { ExecResult } from "/home/cole/RustProjects/active/unlace-theseus/theseus/harness/exec.ts";

export type RefStatus = ExecResult["status"] | "no_output";
export interface RefResult {
  status: RefStatus;
  detail: string;
  errorClass?: string;
  /** The directory holding the unit, kept for every verdict but pass. */
  dir?: string;
  /** How many of each fix-up the unit needed. */
  fixups?: Record<string, number>;
}

interface Segment {
  vaddr: number;
  offset: number;
  filesz: number;
  memsz: number;
}
export interface Symbol {
  addr: number;
  name: string;
  func: boolean;
}

const elfInfo = new Map<string, Promise<{ segments: Segment[]; relocs: number[]; symbols: Symbol[] }>>();

export function info(binary: string) {
  let e = elfInfo.get(binary);
  if (!e) {
    e = readInfo(binary);
    elfInfo.set(binary, e);
  }
  return e;
}

async function readInfo(binary: string) {
  const segs = await run(["readelf", "-lW", binary], { cwd: "/tmp", tail: 400 });
  const segments: Segment[] = [];
  for (const line of segs.output.split("\n")) {
    const m = line.match(/^\s*LOAD\s+0x([0-9a-f]+)\s+0x([0-9a-f]+)\s+0x[0-9a-f]+\s+0x([0-9a-f]+)\s+0x([0-9a-f]+)/);
    if (m) segments.push({ offset: parseInt(m[1]!, 16), vaddr: parseInt(m[2]!, 16), filesz: parseInt(m[3]!, 16), memsz: parseInt(m[4]!, 16) });
  }
  const rel = await run(["readelf", "-rW", binary], { cwd: "/tmp", tail: 1_000_000 });
  const relocs = rel.output
    .split("\n")
    .map((l) => l.match(/^([0-9a-f]{8,16})\s+[0-9a-f]+\s+R_/)?.[1])
    .filter((s): s is string => !!s)
    .map((s) => parseInt(s, 16))
    .sort((a, b) => a - b);
  const nm = await run(["nm", "--defined-only", "-n", binary], { cwd: "/tmp", tail: 1_000_000 });
  const symbols = nm.output
    .split("\n")
    .map((l) => l.match(/^([0-9a-f]+)\s+(\w)\s+(\S+)$/))
    .filter((m): m is RegExpMatchArray => !!m)
    .map((m) => ({ addr: parseInt(m[1]!, 16), name: m[3]!, func: /[Tt]/.test(m[2]!) }));
  return { segments, relocs, symbols };
}

/** The bytes of a global at `addr`: up to the next symbol, at most 4 KiB, zeros past the file image (.bss). */
export async function globalBytes(binary: string, addr: number): Promise<{ bytes: Uint8Array; relocated: boolean } | null> {
  const e = await info(binary);
  const seg = e.segments.find((s) => addr >= s.vaddr && addr < s.vaddr + s.memsz);
  if (!seg) return null;
  const nextSym = e.symbols.find((s) => s.addr > addr)?.addr ?? Infinity;
  const end = Math.min(addr + 4096, seg.vaddr + seg.memsz, nextSym);
  const len = Math.max(1, end - addr);
  const file = readFileSync(binary);
  const out = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    const va = addr + i;
    if (va < seg.vaddr + seg.filesz) out[i] = file[seg.offset + (va - seg.vaddr)]!;
  }
  const relocated = e.relocs.some((r) => r + 8 > addr && r < addr + len);
  return { bytes: out, relocated };
}

/**
 * The globals a unit names, defined from the binary's bytes. Each name's extent is
 * exec.ts's (up to the next symbol, at most 4 KiB) and, as there, a name whose bytes
 * hold a relocated pointer skips the case. Unlike exec.ts, names whose extents
 * overlap share one copy of the bytes at their original distances: a decompiler can
 * name one object twice (`s1` and `unk_4054` = `s1 + 0x34`), and a store through one
 * name must be seen through the other. Each copy keeps its addresses' 16-byte alignment.
 */
export async function defineGlobals(c: CorpusCase, items: { name: string; addr: number }[]): Promise<{ defs: string[] } | { skip: string }> {
  const binary = c.unstripped ?? c.binary;
  const spans: { name: string; addr: number; end: number }[] = [];
  for (const { name, addr } of items) {
    const b = await globalBytes(binary, addr);
    if (!b) return { skip: `${name} is outside the image` };
    if (b.relocated) return { skip: `${name} holds a relocated pointer` };
    spans.push({ name, addr, end: addr + b.bytes.length });
  }
  spans.sort((a, b) => a.addr - b.addr);
  const clusters: { lo: number; hi: number; names: { name: string; addr: number }[] }[] = [];
  for (const s of spans) {
    const last = clusters[clusters.length - 1];
    if (last && s.addr < last.hi) {
      last.hi = Math.max(last.hi, s.end);
      last.names.push(s);
    } else clusters.push({ lo: s.addr - (s.addr % 16), hi: s.end, names: [s] });
  }
  const e = await info(binary);
  const file = readFileSync(binary);
  const defs: string[] = [];
  clusters.forEach((cl, i) => {
    const bytes: number[] = [];
    for (let va = cl.lo; va < cl.hi; va++) {
      const seg = e.segments.find((s) => va >= s.vaddr && va < s.vaddr + s.filesz);
      bytes.push(seg ? file[seg.offset + (va - seg.vaddr)]! : 0);
    }
    defs.push(`__attribute__((aligned(16))) unsigned char refexec_image_${i}[${bytes.length}] = {${bytes.join(",")}};`);
    for (const n of cl.names) defs.push(`__asm__(".globl ${n.name}\\n.set ${n.name}, refexec_image_${i} + ${n.addr - cl.lo}");`);
  });
  return { defs };
}

export function errorClass(stderr: string): string {
  const first = stderr.split("\n").find((l) => /error:/.test(l)) ?? stderr.split("\n")[0] ?? "";
  const msg = first.replace(/^.*?error:\s*/, "");
  const ident = msg.match(/[‘'`]([A-Za-z_]\w*)[’'`]/)?.[1];
  const kind = msg
    .replace(/[‘'`][^’'`]*[’'`]/g, "X")
    .replace(/\d+/g, "N")
    .replace(/[^a-z ]/gi, " ")
    .trim()
    .split(/\s+/)
    .slice(0, 5)
    .join("_")
    .toLowerCase();
  if (ident && /implicit_declaration/.test(kind)) return `${kind}:${ident.replace(/^(_mm\d*_|__builtin_)\w+$/, "$1*")}`;
  return ident && /^[A-Z][A-Z0-9_]+$|^(undefined|float|int|uint|xunknown)\d*$|^_?_?[a-z]*m\d+\w*$/.test(ident) ? `${kind}:${ident}` : kind;
}

/**
 * The decompilers' units are built as GNU C would take them before gcc 14: a
 * pointer stored in an integer or a mismatched pointer type is a warning, not an
 * error (Hex-Rays and Ghidra both print such C). Warnings are not silenced with
 * -w here because a call to an undeclared function must stay an error: it means
 * a fix-up missed a name, and the implicit `int` return would corrupt the run.
 * No floating-point contraction: the binaries (baseline x86-64) have no FMA.
 */
const UNIT_CFLAGS = ["-fpermissive", "-Werror=implicit-function-declaration", "-Wno-int-conversion", "-Wno-incompatible-pointer-types", "-Wno-unused-value", "-Wno-overflow", "-Wno-multichar", "-ffp-contract=off"];

/**
 * Build `unit` (one C file) with the case's harness and the data definitions and
 * run it: the same steps, flags and verdicts as exec.ts's execCase, plus the
 * decompiler's include directories and UNIT_CFLAGS for the unit itself.
 */
export async function buildAndRun(c: CorpusCase, dir: string, unit: string, data: string[], opts: { includes: string[] }): Promise<RefResult> {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "unit.c"), unit);
  writeFileSync(join(dir, "data.c"), data.join("\n") + "\n");
  writeFileSync(join(dir, "harness.c"), c.exec!.harness);
  const cflags = ["-O0", "-w", "-fno-strict-aliasing", ...(c.exec!.cflags ?? [])];
  const inc = opts.includes.flatMap((i) => ["-I", i]);
  const cu = await run(["cc", "-c", ...cflags.filter((f) => f !== "-w"), ...UNIT_CFLAGS, ...inc, join(dir, "unit.c"), "-o", join(dir, "u.o")], { cwd: dir, tail: 2000 });
  if (!cu.ok) {
    const errors = cu.output.split("\n").flatMap((l, i, all) => (/\berror:/.test(l) ? all.slice(i, i + 3) : []));
    return { status: "build_error", detail: errors.join("\n"), errorClass: errorClass(errors.join("\n")), dir };
  }
  const ch = await run(["cc", "-c", ...cflags, join(dir, "harness.c"), "-o", join(dir, "harness.o")], { cwd: dir, tail: 30 });
  if (!ch.ok) return { status: "skipped", detail: `the harness does not build:\n${ch.output}`, dir };
  const cd = await run(["cc", "-c", "-w", join(dir, "data.c"), "-o", join(dir, "data.o")], { cwd: dir, tail: 30 });
  if (!cd.ok) return { status: "skipped", detail: `the data does not build:\n${cd.output}`, dir };
  const link = await run(["cc", "-o", join(dir, "t"), join(dir, "u.o"), join(dir, "harness.o"), join(dir, "data.o"), "-lm", ...(c.exec!.ldflags ?? [])], { cwd: dir, tail: 30 });
  if (!link.ok) {
    if (/undefined reference/.test(link.output)) return { status: "skipped", detail: `link:\n${link.output}`, dir };
    return { status: "build_error", detail: link.output, errorClass: `link_${errorClass(link.output)}`, dir };
  }
  const seconds = String(Math.ceil((c.exec!.timeout_ms ?? 10_000) / 1000));
  const t = await run(["timeout", "-s", "KILL", seconds, join(dir, "t")], { cwd: dir, tail: 30 });
  if (t.ok) {
    if (!process.env.REFEXEC_KEEP) rmSync(dir, { recursive: true, force: true });
    return { status: "pass", detail: "" };
  }
  return { status: "fail", detail: t.output || "nonzero exit", dir };
}

/** exec.ts's own build for unlace's unit (its flags, its header directory), with given data. */
export async function buildAndRunStrict(c: CorpusCase, dir: string, code: string, includeDir: string, data: string[]): Promise<RefResult> {
  writeFileSync(join(dir, "unit.c"), code);
  writeFileSync(join(dir, "data.c"), data.join("\n") + "\n");
  writeFileSync(join(dir, "harness.c"), c.exec!.harness);
  const cflags = ["-O0", "-w", "-fno-strict-aliasing", ...(c.exec!.cflags ?? [])];
  const cu = await run(["cc", "-c", ...cflags, "-I", includeDir, join(dir, "unit.c"), "-o", join(dir, "u.o")], { cwd: dir, tail: 30 });
  if (!cu.ok) return { status: "build_error", detail: cu.output, errorClass: errorClass(cu.output), dir };
  const ch = await run(["cc", "-c", ...cflags, join(dir, "harness.c"), "-o", join(dir, "harness.o")], { cwd: dir, tail: 30 });
  if (!ch.ok) return { status: "skipped", detail: `the harness does not build:\n${ch.output}`, dir };
  const cd = await run(["cc", "-c", "-w", join(dir, "data.c"), "-o", join(dir, "data.o")], { cwd: dir, tail: 30 });
  if (!cd.ok) return { status: "skipped", detail: `the data does not build:\n${cd.output}`, dir };
  const link = await run(["cc", "-o", join(dir, "t"), join(dir, "u.o"), join(dir, "harness.o"), join(dir, "data.o"), "-lm", ...(c.exec!.ldflags ?? [])], { cwd: dir, tail: 30 });
  if (!link.ok) {
    if (/undefined reference/.test(link.output)) return { status: "skipped", detail: `link:\n${link.output}`, dir };
    return { status: "build_error", detail: link.output, errorClass: `link_${errorClass(link.output)}`, dir };
  }
  const seconds = String(Math.ceil((c.exec!.timeout_ms ?? 10_000) / 1000));
  const t = await run(["timeout", "-s", "KILL", seconds, join(dir, "t")], { cwd: dir, tail: 30 });
  if (t.ok) {
    if (!process.env.REFEXEC_KEEP) rmSync(dir, { recursive: true, force: true });
    return { status: "pass", detail: "" };
  }
  return { status: "fail", detail: t.output || "nonzero exit", dir };
}

/** C source split into code and the literals and comments no rewrite may touch. */
export function maskLiterals(src: string): { masked: string; restore: (s: string) => string } {
  const kept: string[] = [];
  const masked = src.replace(/\/\/[^\n]*|\/\*[\s\S]*?\*\/|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'/g, (m) => {
    kept.push(m);
    return `\u0001${kept.length - 1}\u0002`;
  });
  return { masked, restore: (s) => s.replace(/\u0001(\d+)\u0002/g, (_, i) => kept[Number(i)]!) };
}

export const C_KEYWORDS = new Set(
  "auto break case char const continue default do double else enum extern float for goto if inline int long register restrict return short signed sizeof static struct switch typedef union unsigned void volatile while _Bool bool true false nullptr typeof __typeof__ __attribute__ __restrict __inline alignof _Alignof".split(" "),
);
