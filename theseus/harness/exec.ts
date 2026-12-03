// The execution oracle: unlace's C for one function, built and linked against
// the case's own test harness, then run.
//
// `decompile-project` writes the function with its recompile header (the
// typedef prelude, the globals the code names by address, the declared
// callees). The function is renamed to its source name, the callees it calls by
// address are renamed from the unstripped binary's symbols, and every global
// `dat_<addr>` is defined from the binary's own bytes. A global whose bytes hold
// a relocated pointer cannot be copied faithfully, so such a case is skipped
// rather than failed.
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { run } from "theseus";
import type { CorpusCase } from "./corpus.ts";

export type ExecStatus = "pass" | "fail" | "build_error" | "skipped";

export interface ExecResult {
  status: ExecStatus;
  /** What a reader needs: the compiler error, the failing test's output, or why the case was skipped. */
  detail: string;
  /** For build_error: a short class of the first error, e.g. "undeclared:CARRY8". */
  errorClass?: string;
}

interface Segment {
  vaddr: number;
  offset: number;
  filesz: number;
  memsz: number;
}

const elfInfo = new Map<string, { segments: Segment[]; relocs: number[]; symbols: { addr: number; name: string; func: boolean }[]; file?: Buffer }>();

async function info(binary: string) {
  let e = elfInfo.get(binary);
  if (e) return e;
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
  e = { segments, relocs, symbols };
  elfInfo.set(binary, e);
  return e;
}

/** The bytes of a global at `addr`: up to the next symbol, at most 4 KiB, zeros past the file image (.bss). */
async function globalBytes(binary: string, addr: number): Promise<{ bytes: Uint8Array; relocated: boolean } | null> {
  const e = await info(binary);
  const seg = e.segments.find((s) => addr >= s.vaddr && addr < s.vaddr + s.memsz);
  if (!seg) return null;
  const nextSym = e.symbols.find((s) => s.addr > addr)?.addr ?? Infinity;
  const end = Math.min(addr + 4096, seg.vaddr + seg.memsz, nextSym);
  const len = Math.max(1, end - addr);
  const file = (e.file ??= readFileSync(binary));
  const out = new Uint8Array(len);
  for (let i = 0; i < len; i++) {
    const va = addr + i;
    if (va < seg.vaddr + seg.filesz) out[i] = file[seg.offset + (va - seg.vaddr)]!;
  }
  const relocated = e.relocs.some((r) => r + 8 > addr && r < addr + len);
  return { bytes: out, relocated };
}

/** The compiler's first error as a class; `local` holds the names of the case's own functions (renamed from sub_ addresses), which are one class however they are named. */
function errorClass(stderr: string, local: Set<string> = new Set()): string {
  const first = stderr.split("\n").find((l) => /error:/.test(l)) ?? stderr.split("\n")[0] ?? "";
  const msg = first.replace(/^.*?error:\s*/, "");
  const named = msg.match(/[‘'`]([A-Za-z_]\w*)[’'`]/)?.[1];
  const ident = named && local.has(named) ? "local_function" : named;
  const kind = msg
    .replace(/[‘'`][^’'`]*[’'`]/g, "X")
    .replace(/\d+/g, "N")
    .replace(/[^a-z ]/gi, " ")
    .trim()
    .split(/\s+/)
    .slice(0, 5)
    .join("_")
    .toLowerCase();
  // Name the identifier only when it is something unlace emits by name (a helper macro, a core type, an
  // intrinsic, a function it calls without declaring), not one of its variables.
  if (ident && /implicit_declaration/.test(kind)) return `${kind}:${ident.replace(/^(_mm\d*_|__builtin_)\w+$/, "$1*")}`;
  return ident && /^[A-Z][A-Z0-9_]+$|^(undefined|float|int|uint|xunknown)\d*$|^local_function$/.test(ident) ? `${kind}:${ident}` : kind;
}

/** How unlace's unit and the harness are compiled. */
const cflagsOf = (c: CorpusCase) => ["-O0", "-w", "-fno-strict-aliasing", ...(c.exec?.cflags ?? [])];

/** unlace's C for one function, compiled as the tests link it: its objects, in `dir`. */
export interface Unit {
  /** unlace's function and the globals it names by address. */
  objects: string[];
}

/**
 * Decompile the case's function into `dir` and build it: the function and its callees
 * renamed, every `dat_<addr>` global defined from the binary's bytes. `options` are
 * extra unlace arguments (`--option NAME VALUE` pairs) for the decompile.
 */
export async function buildUnit(unlace: string, c: CorpusCase, dir: string, env: Record<string, string>, options: string[] = []): Promise<Unit | ExecResult> {
  if (!c.function) return { status: "skipped", detail: "no source name" };
  const dp = await run([unlace, "decompile-project", c.binary, "-o", join(dir, "u"), "--addr", c.address, "--max-fn-seconds", "60", ...options], { cwd: dir, env, tail: 40 });
  const files = existsSync(join(dir, "u")) ? readdirSync(join(dir, "u")) : [];
  const cFile = files.find((f) => f.endsWith(".c"));
  const hFile = files.find((f) => f.endsWith(".h"));
  if (!dp.ok || !cFile || !hFile) return { status: "build_error", detail: `decompile-project failed:\n${dp.output}`, errorClass: "decompile_project_failed" };
  let code = readFileSync(join(dir, "u", cFile), "utf8");
  let header = readFileSync(join(dir, "u", hFile), "utf8");
  const own = code.match(/\/\/ Function: (\S+) @/)?.[1];
  if (!own) return { status: "skipped", detail: "no function in the export" };
  if (/\(error:/.test(code.split("\n").find((l) => l.startsWith("// Function:")) ?? "")) return { status: "skipped", detail: "unlace failed on the function" };

  // Names: the function itself, then its callees by address.
  const rename = (from: string, to: string) => {
    const re = new RegExp(`\\b${from}\\b`, "g");
    code = code.replace(re, to);
    header = header.replace(re, to);
  };
  rename(own, c.function);
  const local = new Set([c.function]);
  const symbolsOf = c.unstripped ? (await info(c.unstripped)).symbols : [];
  for (const callee of new Set(code.match(/\bsub_[0-9a-f]+\b/g) ?? [])) {
    const addr = parseInt(callee.slice(4), 16);
    const sym = symbolsOf.find((s) => s.func && s.addr === addr);
    if (!sym) return { status: "skipped", detail: `calls ${callee}, which has no name to link against` };
    rename(callee, sym.name);
    local.add(sym.name);
  }
  writeFileSync(join(dir, "u", cFile), code);
  writeFileSync(join(dir, "u", hFile), header);

  // Globals named by address, defined from the binary's bytes.
  const globals = [...new Set(header.match(/\bdat_[0-9a-f]+\b/g) ?? [])];
  const data: string[] = [];
  for (const g of globals) {
    const b = await globalBytes(c.unstripped ?? c.binary, parseInt(g.slice(4), 16));
    if (!b) return { status: "skipped", detail: `${g} is outside the image` };
    if (b.relocated) return { status: "skipped", detail: `${g} holds a relocated pointer` };
    data.push(`__attribute__((aligned(16))) unsigned char ${g}[${b.bytes.length}] = {${[...b.bytes].join(",")}};`);
  }
  writeFileSync(join(dir, "data.c"), data.join("\n") + "\n");

  const cu = await run(["cc", "-c", ...cflagsOf(c), "-I", join(dir, "u"), join(dir, "u", cFile), "-o", join(dir, "u.o")], { cwd: dir, tail: 30 });
  if (!cu.ok) return { status: "build_error", detail: cu.output, errorClass: errorClass(cu.output, local) };
  const cd = await run(["cc", "-c", "-w", join(dir, "data.c"), "-o", join(dir, "data.o")], { cwd: dir, tail: 30 });
  if (!cd.ok) return { status: "skipped", detail: `the data does not build:\n${cd.output}` };
  return { objects: [join(dir, "u.o"), join(dir, "data.o")] };
}

/** `options` are extra unlace arguments (`--option NAME VALUE` pairs) for the decompile. */
export async function execCase(unlace: string, c: CorpusCase, scratch: string, env: Record<string, string>, options: string[] = []): Promise<ExecResult> {
  if (!c.exec || !c.function) return { status: "skipped", detail: "no test" };
  const dir = join(scratch, `exec-${createHash("sha256").update(`${unlace}\0${c.id}\0${options.join(" ")}`).digest("hex").slice(0, 16)}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  try {
    const unit = await buildUnit(unlace, c, dir, env, options);
    if ("status" in unit) return unit;
    writeFileSync(join(dir, "harness.c"), c.exec.harness);
    const ch = await run(["cc", "-c", ...cflagsOf(c), join(dir, "harness.c"), "-o", join(dir, "harness.o")], { cwd: dir, tail: 30 });
    if (!ch.ok) return { status: "skipped", detail: `the harness does not build:\n${ch.output}` };
    const link = await run(["cc", "-o", join(dir, "t"), unit.objects[0]!, join(dir, "harness.o"), ...unit.objects.slice(1), "-lm", ...(c.exec.ldflags ?? [])], { cwd: dir, tail: 30 });
    if (!link.ok) {
      // An unresolved name is the harness's gap (a helper it does not define), not unlace's.
      if (/undefined reference/.test(link.output)) return { status: "skipped", detail: `link:\n${link.output}` };
      return { status: "build_error", detail: link.output, errorClass: `link_${errorClass(link.output)}` };
    }
    const seconds = String(Math.ceil((c.exec.timeout_ms ?? 10_000) / 1000));
    const t = await run(["timeout", "-s", "KILL", seconds, join(dir, "t")], { cwd: dir, tail: 30 });
    return t.ok ? { status: "pass", detail: "" } : { status: "fail", detail: t.output || "nonzero exit" };
  } finally {
    if (!process.env.THESEUS_KEEP_EXEC) rmSync(dir, { recursive: true, force: true });
  }
}
