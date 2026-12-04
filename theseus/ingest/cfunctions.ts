// C functions in their source and in object files, for the ingests that build a test suite's
// programs and swap one function in (torture.ts, coreutils.ts): a definition in the source,
// static functions and variables made global, an object's symbols and code.
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, readFileSync, renameSync } from "node:fs";
import { run } from "theseus";

/** `src` with comments, the contents of string and character literals, and preprocessor lines blanked, offsets kept. */
export function mask(src: string): string {
  const out = src.split("");
  const blank = (a: number, b: number) => {
    for (let k = a; k < b; k++) if (out[k] !== "\n") out[k] = " ";
  };
  let lineStart = true;
  for (let i = 0; i < src.length; ) {
    const c = src[i]!;
    if (lineStart && c === "#") {
      let j = i;
      while (j < src.length && src[j] !== "\n") j += src[j] === "\\" && src[j + 1] === "\n" ? 2 : 1;
      blank(i, j);
      i = j;
      continue;
    }
    if (c === "\n") lineStart = true;
    else if (c !== " " && c !== "\t") lineStart = false;
    if (src.startsWith("/*", i)) {
      const j = src.indexOf("*/", i + 2);
      const end = j < 0 ? src.length : j + 2;
      blank(i, end);
      i = end;
    } else if (src.startsWith("//", i)) {
      const j = src.indexOf("\n", i);
      const end = j < 0 ? src.length : j;
      blank(i, end);
      i = end;
    } else if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < src.length && src[j] !== c && src[j] !== "\n") j += src[j] === "\\" ? 2 : 1;
      blank(i + 1, Math.min(j, src.length));
      i = j + 1;
    } else i++;
  }
  return out.join("");
}

export interface Definition {
  start: number;
  end: number;
  /** The text before the body: return type, declarator, attributes, K&R parameter declarations. */
  head: string;
}

/** The brace depth at each offset of masked source. */
export function braceDepth(m: string): Int32Array {
  const depth = new Int32Array(m.length + 1);
  for (let i = 0, d = 0; i < m.length; i++) {
    depth[i] = d;
    if (m[i] === "{") d++;
    else if (m[i] === "}") d = Math.max(0, d - 1);
  }
  return depth;
}

/** The file-scope definition of function `name`, modern or K&R. */
export function definition(src: string, m: string, name: string): Definition | undefined {
  const depth = braceDepth(m);
  for (const hit of m.matchAll(new RegExp(`\\b${name}\\s*\\(`, "g"))) {
    if (depth[hit.index] !== 0) continue;
    let k = hit.index + hit[0].length;
    for (let p = 1; k < m.length && p; k++) p += m[k] === "(" ? 1 : m[k] === ")" ? -1 : 0;
    const open = m.indexOf("{", k);
    if (open < 0) continue;
    const between = m.slice(k, open);
    const params = m.slice(hit.index + hit[0].length, k - 1);
    // Modern: nothing but attributes before the body. K&R: identifiers in the list, declarations before the body.
    const modern = !/[;=,]/.test(between.replace(/__attribute__\s*\(\(.*?\)\)/gs, ""));
    const knr = /^\s*[A-Za-z_]\w*(\s*,\s*[A-Za-z_]\w*)*\s*$/.test(params) && /;\s*$/.test(between) && !/=/.test(between);
    if (!modern && !knr) continue;
    let end = open;
    for (let p = 0; end < m.length; end++) {
      if (m[end] === "{") p++;
      else if (m[end] === "}" && --p === 0) break;
    }
    let start = hit.index;
    while (start > 0 && !/[;}]/.test(m[start - 1]!)) start--;
    while (/\s/.test(src[start] ?? "")) start++;
    return { start, end: end + 1, head: src.slice(start, open) };
  }
  return undefined;
}

/** Whether a file-scope declaration of `name` says inline (`inline`, `__inline`, `__inline__`). */
export const declaredInline = (m: string, name: string) => new RegExp(`(?<!\\w)(?:__)?inline(?:__)?(?!\\w)[^;{}]*\\b${name}\\s*\\(`).test(m);
/** C23's keywords: gcc 15 builds unlace's C as C23, where a function cannot have these names. */
export const C23_KEYWORDS = new Set(["bool", "true", "false", "nullptr", "static_assert", "thread_local", "alignas", "alignof", "constexpr", "typeof", "typeof_unqual"]);

/**
 * `src` with `static` dropped from the file-scope declarations of the functions
 * `names`, offsets kept: they get a global symbol, so the program calls them
 * through it like its other functions.
 */
export function destatic(src: string, m: string, names: Set<string>): string {
  // Attributes blanked, so their parentheses do not end a declaration.
  const plain = m.replace(/__attribute__\s*\(\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)\)/g, (s) => " ".repeat(s.length));
  const depth = braceDepth(plain);
  const out = src.split("");
  for (const hit of plain.matchAll(/\bstatic\b[^;{}()=]*?\b([A-Za-z_]\w*)\s*\(/g)) {
    if (depth[hit.index] === 0 && names.has(hit[1]!)) out.splice(hit.index, 6, ..."      ");
  }
  return out.join("");
}

/**
 * `src` with `static` dropped from its file-scope variables, offsets kept: the
 * control's copy of a function then reaches the program's own variables through
 * their names (a static's references go through its section, out of reach).
 */
export function destaticData(src: string, m: string): string {
  const plain = m.replace(/__attribute__\s*\(\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\)\)/g, (s) => " ".repeat(s.length));
  const depth = braceDepth(plain);
  const out = src.split("");
  for (const hit of plain.matchAll(/\bstatic\b/g)) {
    if (depth[hit.index] !== 0) continue;
    // Up to the initializer or the end, past a struct's members: a parenthesis first is a function's.
    let k = hit.index;
    for (let nest = 0; k < plain.length; k++) {
      if (plain[k] === "{") nest++;
      else if (plain[k] === "}") nest--;
      else if (nest === 0 && /[=;(]/.test(plain[k]!)) break;
    }
    if (plain[k] !== "(") out.splice(hit.index, 6, ..."      ");
  }
  return out.join("");
}

/** The object's functions of a binding: name -> size. */
export async function functions(object: string, binding: "GLOBAL" | "LOCAL"): Promise<Map<string, number>> {
  const r = await run(["readelf", "-sW", object], { cwd: "/tmp", tail: 100_000 });
  const out = new Map<string, number>();
  for (const l of r.output.split("\n")) {
    const m = l.match(/^\s*\d+:\s+[0-9a-f]+\s+(0x[0-9a-f]+|\d+)\s+FUNC\s+(\w+)\s+\w+\s+\d+\s+(\S+)$/);
    if (m && (m[2] === binding || (binding === "GLOBAL" && m[2] === "WEAK"))) out.set(m[3]!, Number(m[1]));
  }
  return out;
}

/** The global symbols an object defines. */
export async function definedGlobals(object: string): Promise<Set<string>> {
  const r = await run(["readelf", "-sW", object], { cwd: "/tmp", tail: 100_000 });
  const out = new Set<string>();
  for (const l of r.output.split("\n")) {
    const m = l.match(/^\s*\d+:\s+[0-9a-f]+\s+(?:0x[0-9a-f]+|\d+)\s+\w+\s+(GLOBAL|WEAK)\s+\w+\s+(\w+)\s+(\S+)$/);
    if (m && m[2] !== "UND") out.add(m[3]!);
  }
  return out;
}

/** The function's code in the object, addresses left out: equal for the same code at two -O levels. */
export async function codeKey(object: string, fn: string): Promise<string> {
  const r = await run(["objdump", "-dr", "--no-show-raw-insn", `--disassemble=${fn}`, object], { cwd: "/tmp", tail: 1_000_000 });
  const body = r.output
    .split("\n")
    .filter((l) => /^\s+[0-9a-f]+:/.test(l))
    .map((l) => l.replace(/^\s+[0-9a-f]+:\s*/, "").replace(/\b[0-9a-f]+ </g, "<"))
    .join("\n");
  return createHash("sha256").update(body).digest("hex");
}

export interface Calls {
  libc: boolean;
  local: boolean;
}

export async function callsOf(exe: string, fn: string): Promise<Calls> {
  const r = await run(["objdump", "-d", "--no-show-raw-insn", `--disassemble=${fn}`, exe], { cwd: "/tmp", tail: 100_000 });
  const calls = { libc: false, local: false };
  for (const line of r.output.split("\n")) {
    const target = line.match(/\t(?:call|jmp)\S*\s.*<([^>]+)>\s*$/)?.[1];
    if (!target || target.startsWith(`${fn}+`) || target === fn) continue;
    if (target.includes("@")) calls.libc = true;
    else calls.local = true;
  }
  return calls;
}

/** The function's shape as sampling strata, from its source and its code. */
export function shapeFeatures(body: string, fn: string, size: number, calls: Calls): Record<string, boolean> {
  const b = mask(body);
  const f: Record<string, boolean> = {
    has_loop: /\b(for|while)\s*\(|\bdo\s*\{/.test(b),
    has_switch: /\bswitch\s*\(/.test(b),
    has_recursion: (b.match(new RegExp(`\\b${fn}\\s*\\(`, "g")) ?? []).length > 1,
    has_goto: /\bgoto\b/.test(b),
    uses_float: /\b(float|double)\b/.test(b),
    uses_long_double: /\blong\s+double\b/.test(b),
    uses_complex: /\b_Complex\b|__complex__/.test(b),
    uses_int128: /__int128/.test(b),
    uses_vector: /vector_size|__m128|__m256|\b_mm_/.test(b),
    uses_bitfield: /:\s*\d+\s*[;,]/.test(b) && /\b(struct|union)\b/.test(b),
    uses_varargs: /\.\.\.|\bva_(arg|start|list)\b/.test(b),
    uses_builtin: /__builtin_/.test(b),
    uses_setjmp: /\b(setjmp|longjmp)\b/.test(b),
    calls_libc: calls.libc,
    calls_local: calls.local,
    [size < 128 ? "size_small" : size < 512 ? "size_medium" : "size_large"]: true,
  };
  return Object.fromEntries(Object.entries(f).filter(([, v]) => v));
}

/** `from` moved to `to` unless `to` holds the same bytes; whether it did. */
export function place(from: string, to: string): boolean {
  if (existsSync(to) && readFileSync(to).equals(readFileSync(from))) return false;
  const tmp = `${to}.${process.pid}.tmp`;
  copyFileSync(from, tmp);
  renameSync(tmp, to);
  return true;
}
