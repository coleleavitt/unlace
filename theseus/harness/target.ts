// unlace against IDA 9.5 and Ghidra 12.1 (and angr and RetDec, where a case has their
// output) over many corpora, with a model as the comparison and, where a case has tests,
// the tests as an oracle.
//
// A case is one function of a stripped binary from one of the datasets under
// ~/.cache/theseus/datasets (see corpus.ts and theseus/ingest/). The references'
// outputs were computed once per binary at ingest; only unlace runs on every
// build. Three oracles, in order:
//   1. unlace fails on the function (an error, a timeout): a crash, keyed by its class.
//   2. the case has tests: unlace's C is built and linked with the case's harness, or into
//      the program the function came from in its place, and run. It does not build
//      (recompile_fails), or it fails the tests (tests_fail). When it passes a harness's
//      tests, a fuzzer calls it and the original function on many other inputs (fuzz.ts):
//      a difference is a divergence too (diverges).
//   3. a judge (a model) reads the source when there is one, the references' outputs and
//      unlace's, and says whether unlace's output is wrong or worse, naming the defect as an
//      aspect and a category. That pair is the fingerprint.
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import { AGENT_MODEL, answerWithTool, fingerprint, fingerprintLine, run, type Build, type Case, type CheckHint, type Divergence, type Target } from "theseus";
import { caseById, type CorpusCase, loadDataset, sample } from "./corpus.ts";
import { buildUnit, decompAll, declarations, execCase, type ExecResult, PRELUDE } from "./exec.ts";
import { type FuzzResult, fuzzCase } from "./fuzz.ts";

/** The project root (this file is theseus/harness/target.ts): the judge's cache and the known categories live under its .theseus/. */
const ROOT = join(import.meta.dir, "..", "..");
const INGEST = join(import.meta.dir, "..", "ingest");
const JUDGE_MODEL = process.env.THESEUS_JUDGE_MODEL ?? AGENT_MODEL;
const SPECS_ENV = { UNLACE_SPECS: join(ROOT, "specs") };

interface Verdict {
  judgement: "unlace_wrong" | "unlace_worse" | "comparable" | "unlace_better";
  aspect: string;
  category: string;
  evidence: string;
}

const ASPECTS = ["prototype", "control_flow", "types", "expressions", "memory_access", "calls", "variables", "constants"];

const refFiles = new Map<string, Record<string, string>>();
function refText(path: string | undefined, address: string): string | undefined {
  if (!path || !existsSync(path)) return undefined;
  let m = refFiles.get(path);
  if (!m) {
    m = JSON.parse(readFileSync(path, "utf8")) as Record<string, string>;
    refFiles.set(path, m);
  }
  return m[address];
}

interface ExtraRef {
  /** The tool and its version, from the .meta.json written next to its output. */
  label: string;
  /** The language it printed: c, or rust or go (angr on a Rust or Go binary). */
  flavor: string;
  text: string;
}

/** The references only some cases have (angr, RetDec), each where it did not fail on the function. */
function extraRefs(c: CorpusCase): ExtraRef[] {
  const out: ExtraRef[] = [];
  for (const [tool, name] of [["angr", "angr"], ["retdec", "RetDec"]] as const) {
    const path = c.refs?.[tool];
    const text = refText(path, c.address);
    if (!text || text.startsWith("// decompile failed")) continue;
    const metaPath = path!.replace(/\.json$/, ".meta.json");
    const meta = existsSync(metaPath) ? JSON.parse(readFileSync(metaPath, "utf8")) : {};
    out.push({ label: `${name} ${meta.version ?? ""}`.trim(), flavor: meta.flavor ?? "c", text });
  }
  return out;
}

interface Decompiled {
  ok: boolean;
  text: string;
  error?: string;
}

let decompiles = 0;

async function decompile(unlace: string, binary: string, address: string, options: string[] = []): Promise<Decompiled> {
  // The JSON goes to a file: unlace's notes on stderr (a Rust body's unstructured gotos) would otherwise follow it and spoil the parse.
  const out = join(tmpdir(), `theseus-decompile-${process.pid}-${decompiles++}.json`);
  const cmd = [unlace, "decompile", binary, address, "--addr", "--json", "--omit", "line_mappings,variables", "--max-fn-seconds", "60", ...options];
  // A kept build may come from a worktree that is gone, and unlace finds its specs through the checkout it was built in.
  const r = await run(["sh", "-c", `"$@" > ${out}`, "sh", ...cmd], { cwd: "/tmp", tail: 40, env: SPECS_ENV });
  try {
    const j = JSON.parse(readFileSync(out, "utf8"));
    const f = j.functions?.[0];
    if (j.error || !f) return { ok: false, text: r.output.slice(-2000), error: String(j.error ?? "no function") };
    if (f.error) return { ok: false, text: f.code ?? "", error: String(f.error) };
    return { ok: true, text: f.code };
  } catch {
    return { ok: false, text: r.output.slice(-2000), error: r.output.split("\n").filter(Boolean).slice(-3).join(" ") || "no output" };
  } finally {
    rmSync(out, { force: true });
  }
}

/** A failure's class: the stage a timeout was in, or the first line of a panic, without numbers. */
function errorClass(error: string): string {
  const budget = error.match(/budget exceeded \([^)]*\) in (?:action )?(\w+)(?: \(busiest rule (\w+)\))?/);
  if (budget) return `timeout_in_${budget[2] ?? budget[1]}`;
  if (/panicked at/.test(error)) return `panic_${(error.match(/panicked at ([\w/.-]+)/)?.[1] ?? "unknown").split("/").pop()}`;
  return error.replace(/0x[0-9a-f]+|\d+/g, "N").replace(/[^a-z_ ]/gi, " ").trim().split(/\s+/).slice(0, 4).join("_").toLowerCase() || "error";
}

/** The functions with tests the reach check runs: a fixed spread over the datasets with C test harnesses, the same for every fix. */
function reachCases(): CorpusCase[] {
  const n = Number(process.env.THESEUS_REACH_CASES ?? 200);
  const names = (process.env.THESEUS_REACH_DATASETS ?? "humaneval,mbpp,exebench").split(",");
  const per = names.map((d) => loadDataset(d).filter((c) => c.exec && "harness" in c.exec && c.function));
  const step = per.map((cs) => Math.max(1, Math.floor(cs.length / Math.ceil(n / names.length))));
  const out: CorpusCase[] = [];
  for (let i = 0; out.length < n; i++) {
    const row = per.map((cs, d) => cs[i * step[d]!]).filter((c): c is CorpusCase => !!c);
    if (row.length === 0) break;
    out.push(...row.slice(0, n - out.length));
  }
  return out;
}

async function inParallel<T>(items: T[], limit: number, job: (item: T) => Promise<void>): Promise<void> {
  let next = 0;
  await Promise.all(Array.from({ length: Math.min(limit, items.length) }, async () => {
    while (next < items.length) await job(items[next++]!);
  }));
}

// ---- the judge ---------------------------------------------------------------

const SYSTEM = `You compare decompiler outputs for one function. The decompiler under test is unlace; the references are IDA 9.5 (Hex-Rays) and Ghidra 12.1, and for some functions angr and RetDec. Decide whether unlace's output is worse than it should be, and name the single most important defect.

When the original source is shown, judge against it and against the best reference. When there is no source, judge against the references only.
unlace is "unlace_wrong" when its code computes something different from the source (or, without source, from what the references agree the function does): a wrong condition, constant or operand, a lost or extra side effect, a signedness or width error that changes results, a missing or extra parameter that changes meaning, control flow that cannot happen (a panic or trap on a path that continues), or tests that fail when its output is recompiled.
unlace is "unlace_worse" when it is correct but clearly less faithful than the best reference: lost structure (a switch as an if-chain when a reference recovered the switch, loops as gotos), types a reference got right (a pointer as an integer, a struct field as a raw offset, a float as an integer), lost parameters or return values, noise casts or temporaries that obscure the code.
Naming, the spelling of a type of the same size and kind (int, int4, __int64, i32 of the right width), formatting, the output language (unlace and angr may print Rust for a Rust binary where the other references print C) and equivalent expressions are not defects. If unlace is as good as the best reference, answer "comparable", or "unlace_better" when it is clearly better.

Name the defect as an aspect (${ASPECTS.join(", ")}) and a category: a short snake_case name for the class of defect, general enough that the same mistake in another function gets the same name (switch_as_if_chain, float_return_as_int, struct_field_as_offset). Reuse a known category whenever it describes the same class.`;

function judgeKey(parts: string[]): string {
  const h = createHash("sha256");
  for (const p of parts) h.update(p).update("\0");
  return h.digest("hex").slice(0, 16);
}

function knownCategories(root: string): string[] {
  const out = new Map<string, string>();
  const threads = join(root, ".theseus", "threads.json");
  if (existsSync(threads)) {
    for (const t of Object.values(JSON.parse(readFileSync(threads, "utf8"))) as any[]) {
      if (t.fingerprint) out.set(`${t.fingerprint.step}/${t.fingerprint.piece}`, t.title);
    }
  }
  const cache = join(root, ".theseus", "judge-cache.jsonl");
  if (existsSync(cache)) {
    for (const line of readFileSync(cache, "utf8").split("\n").filter(Boolean)) {
      const v = JSON.parse(line).verdict as Verdict;
      if (v.judgement.startsWith("unlace_w") && !out.has(`${v.aspect}/${v.category}`)) out.set(`${v.aspect}/${v.category}`, v.evidence.slice(0, 120));
    }
  }
  return [...out.entries()].slice(0, 80).map(([k, v]) => `- ${k}: ${v}`);
}

interface JudgeInput {
  source?: string;
  context?: string;
  language: string;
  compiler?: string;
  opt?: string;
  tests?: ExecResult;
}

const fence = (lang: string) => (lang === "rust" ? "rust" : lang === "cpp" ? "cpp" : "c");

export async function judge(root: string, c: JudgeInput, outputs: { ida?: string; ghidra?: string; extra: ExtraRef[]; unlace: string }, hint?: CheckHint): Promise<Verdict> {
  const target = hint?.fingerprint ? `${hint.fingerprint.step}/${hint.fingerprint.piece}` : "";
  const testLine = c.tests && c.tests.status !== "skipped" ? `${c.tests.status}\n${c.tests.detail.slice(0, 1500)}` : "";
  // The extra references join the key only when a case has them: the cached verdicts of cases without them stay valid.
  const key = judgeKey([JUDGE_MODEL, SYSTEM, c.source ?? "", c.compiler ?? "", c.opt ?? "", outputs.ida ?? "", outputs.ghidra ?? "", outputs.unlace, target, testLine, ...outputs.extra.flatMap((r) => [r.label, r.text])]);
  const cachePath = join(root, ".theseus", "judge-cache.jsonl");
  if (existsSync(cachePath)) {
    for (const line of readFileSync(cachePath, "utf8").split("\n").filter(Boolean)) {
      const e = JSON.parse(line);
      if (e.key === key) return e.verdict;
    }
  }
  const pending = inFlight.get(key);
  if (pending) return pending;
  // The primary build and its controls often print the same function the same way; they share one call.
  const asked = askJudge(root, c, outputs, target, testLine, key, cachePath, hint).finally(() => inFlight.delete(key));
  inFlight.set(key, asked);
  return asked;
}

const inFlight = new Map<string, Promise<Verdict>>();

async function askJudge(
  root: string,
  c: JudgeInput,
  outputs: { ida?: string; ghidra?: string; extra: ExtraRef[]; unlace: string },
  target: string,
  testLine: string,
  key: string,
  cachePath: string,
  hint?: CheckHint,
): Promise<Verdict> {
  const known = knownCategories(root);
  const built = [c.compiler, c.opt && `-${c.opt}`].filter(Boolean).join(" ");
  const source = c.source
    ? `Source (${c.language}${built ? `, compiled with ${built}` : ""}, then stripped):\n\`\`\`${fence(c.language)}\n${c.context ? `${c.context.slice(0, 3000)}\n` : ""}${c.source}\n\`\`\``
    : `No source: a stripped ${c.language} binary${built ? ` (${built})` : ""}. Judge against the references only.`;
  const tests = testLine
    ? `\n\nunlace's C for this function was recompiled and run against the function's tests: ${c.tests!.status === "pass" ? "it passes them." : c.tests!.status === "fail" ? `it FAILS them:\n${c.tests!.detail.slice(0, 1500)}` : `it does not build:\n${c.tests!.detail.slice(0, 1500)}`}`
    : "";
  const user = `${source}

IDA 9.5:
\`\`\`c
${outputs.ida ?? "(not available)"}
\`\`\`

Ghidra 12.1:
\`\`\`c
${outputs.ghidra ?? "(not available)"}
\`\`\`
${outputs.extra.map((r) => `\n${r.label}:\n\`\`\`${r.flavor}\n${r.text}\n\`\`\`\n`).join("")}
unlace (under test):
\`\`\`${fence(c.language)}
${outputs.unlace}
\`\`\`${tests}

Known categories:
${known.length ? known.join("\n") : "(none yet)"}
${target ? `\nThis check is for the defect ${target} (${hint!.title}). If unlace's output shows that defect, name it exactly ${target}.` : ""}`;
  const verdict = await answerWithTool<Verdict>(JUDGE_MODEL, SYSTEM, user, {
    name: "verdict",
    description: "Record the comparison.",
    input_schema: {
      type: "object",
      properties: {
        judgement: { type: "string", enum: ["unlace_wrong", "unlace_worse", "comparable", "unlace_better"] },
        aspect: { type: "string", enum: ASPECTS },
        category: { type: "string", description: "snake_case class of the defect; for comparable or better, the closest aspect's main difference or 'none'." },
        evidence: { type: "string", description: "One or two sentences quoting the lines that show it." },
      },
      required: ["judgement", "aspect", "category", "evidence"],
    },
  });
  mkdirSync(join(root, ".theseus"), { recursive: true });
  appendFileSync(cachePath, JSON.stringify({ key, verdict }) + "\n");
  return verdict;
}

function divergence(v: Verdict, tests?: ExecResult): Divergence | null {
  if (tests?.status === "fail") {
    // The tests decide; the judge only names the defect.
    return { step: v.aspect, label: v.judgement === "comparable" || v.judgement === "unlace_better" ? "fails_tests" : v.category, pieceIndex: 1, pieceCount: 1, legacyText: null, portText: `${v.evidence}\n${tests.detail.slice(0, 500)}`, relation: "tests_fail", legacyLen: 0, portLen: 0, firstDiffByte: 0 };
  }
  if (v.judgement !== "unlace_wrong" && v.judgement !== "unlace_worse") return null;
  return { step: v.aspect, label: v.category, pieceIndex: 1, pieceCount: 1, legacyText: null, portText: v.evidence, relation: v.judgement === "unlace_wrong" ? "judged_wrong" : "judged_worse", legacyLen: 0, portLen: 0, firstDiffByte: 0 };
}

function failure(d: Decompiled): Divergence {
  return { step: "decompile", label: errorClass(d.error ?? d.text), pieceIndex: 0, pieceCount: 0, legacyText: null, portText: (d.error ?? d.text).slice(0, 2000), relation: "crash", legacyLen: -1, portLen: -1, firstDiffByte: -1 };
}

/** unlace's function passes the tests but computes something else than the original on another input. */
function fuzzDivergence(f: FuzzResult): Divergence {
  return { step: "fuzz", label: f.label ?? "differs", pieceIndex: 0, pieceCount: 0, legacyText: null, portText: f.detail.slice(0, 2000), relation: "diverges", legacyLen: 0, portLen: 0, firstDiffByte: 0 };
}

function recompileFailure(t: ExecResult): Divergence {
  return { step: "recompile", label: t.errorClass ?? "build_error", pieceIndex: 0, pieceCount: 0, legacyText: null, portText: t.detail.slice(0, 2000), relation: "recompile_fails", legacyLen: 0, portLen: 0, firstDiffByte: 0 };
}

/**
 * unlace's contract for Rust output is that it parses (docs/spec/09-emission.md,
 * "syn::parse_file validity, not rustc compilation"). rustfmt runs rustc's own
 * parser; its first parse error, as a class, is the defect.
 */
async function rustParseError(text: string): Promise<{ label: string; output: string } | null> {
  const r = await run(["rustfmt", "--edition", "2024", "--emit", "stdout"], { cwd: "/tmp", input: new TextEncoder().encode(text), tail: 60 });
  if (r.ok) return null;
  const first = r.output.split("\n").find((l) => /^error(\[E\d+\])?:/.test(l));
  if (!first) return null; // rustfmt's own failures (error[internal]) are not parse errors
  const label = first.replace(/^error(\[E\d+\])?:\s*/, "").replace(/`[^`]*`/g, "X").replace(/[^A-Za-z_ ]/g, " ").trim().split(/\s+/).slice(0, 8).join("_").toLowerCase();
  return { label: `rust_parse_${label}`, output: r.output };
}

/**
 * A compiler error as a class. Quoted names become X, except the kinds unlace
 * prints for a whole class of output (dat_/sub_/struct_ names, Ghidra-style
 * piece members, p-code helpers); numbers become N, but "expected 0" (a
 * prototype with no parameters) stays apart from a real arity mismatch.
 */
function compileErrorClass(message: string): string {
  return message
    .replace(/;?\s*did you mean [‘'`][^’'`]*[’'`]\??/g, "")
    .replace(/expected 0,/g, "expected none,")
    .replace(/[‘'`]_\d+_\d+_[’'`]/g, " piece_member ")
    .replace(/[‘'`](dat|sub|struct)_[0-9a-f]+[’'`]/g, (_, kind: string) => ` ${kind}_N `)
    .replace(/[‘'`]([A-Z][A-Z0-9_]*)[’'`]/g, (_, name: string) => ` ${name.replace(/\d+/g, "N")} `)
    .replace(/[‘'`][^’'`]*[’'`]/g, " X ")
    .replace(/\d+/g, "N")
    .replace(/[^A-Za-z_ ]/g, " ")
    .trim()
    .split(/\s+/)
    .slice(0, 10)
    .join("_")
    .toLowerCase();
}

/**
 * A whole program: every function decompiled into one project, every file
 * compiled. On traffic the most frequent class of compile error is the defect;
 * with a thread's hint, the defect is that thread's class while any of it is left.
 */
async function evaluateProgram(c: CorpusCase, build: Build, scratch: string, hint?: CheckHint): Promise<{ d: Divergence | null; report: string[] }> {
  const dir = join(scratch, `program-${judgeKey([build.id, c.id])}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const project = join(dir, "p");
  mkdirSync(project, { recursive: true });
  const dp = await decompAll(build.artifact, [c.binary, "--max-fn-seconds", "20"], join(dir, "decomp.c"), { cwd: dir, env: SPECS_ENV });
  const code = dp.code;
  const functions = (code.match(/^\/\/ Function: /gm) ?? []).length;
  if (!dp.ok || functions === 0) {
    rmSync(dir, { recursive: true, force: true });
    return { d: failure({ ok: false, text: dp.output, error: `decomp_all failed: ${dp.output.split("\n").slice(-2).join(" ")}` }), report: [`--- unlace decomp_all ---`, dp.output.split("\n").slice(-40).join("\n")] };
  }
  writeFileSync(join(project, "all.c"), PRELUDE + declarations(code) + code);
  const files = ["all.c"];
  const errors: string[] = [];
  for (const f of files) {
    const r = await run(["cc", "-fsyntax-only", "-w", "-std=gnu11", "-I", project, join(project, f)], { cwd: project, tail: 1_000_000 });
    errors.push(...r.output.split("\n").filter((l) => / error: /.test(l)));
  }
  rmSync(dir, { recursive: true, force: true });
  const head = `${c.id}: ${functions} functions decompiled into one project (${files.length} file${files.length === 1 ? "" : "s"}), compiled with cc -fsyntax-only -std=gnu11`;
  if (errors.length === 0) return { d: null, report: [head, "no compile errors"] };
  const byClass = new Map<string, string[]>();
  for (const e of errors) {
    const cls = compileErrorClass(e.replace(/^.*? error: /, ""));
    byClass.set(cls, [...(byClass.get(cls) ?? []), e]);
  }
  const ranked = [...byClass].sort((a, b) => b[1].length - a[1].length);
  const asked = hint?.fingerprint?.step === "project" ? hint.fingerprint.piece : undefined;
  if (asked && !byClass.has(asked)) return { d: null, report: [head, `none of ${asked} is left; ${errors.length} other compile errors:`, ...ranked.slice(0, 10).map(([cls, es]) => `  ${String(es.length).padStart(5)}  ${cls}`)] };
  const [top, examples] = asked ? [asked, byClass.get(asked)!] : ranked[0]!;
  const report = [
    head,
    `${errors.length} compile errors in ${byClass.size} classes; the defect is ${asked ? "this thread's class" : "the most frequent"}:`,
    ...ranked.slice(0, 10).map(([cls, es]) => `  ${String(es.length).padStart(5)}  ${cls}`),
    "",
    `examples of ${top}:`,
    ...examples.slice(0, 5).map((e) => `  ${e.replace(/^.*\/p\//, "")}`),
  ];
  const d: Divergence = { step: "project", label: top, pieceIndex: 0, pieceCount: 0, legacyText: null, portText: report.slice(1).join("\n").slice(0, 2000), relation: "recompile_fails", legacyLen: 0, portLen: 0, firstDiffByte: 0 };
  return { d, report };
}

/**
 * A reference decompiles the function that contains an address, and IDA counts a
 * compiler's cold block (`f.cold`, often just `call abort`) as part of its parent:
 * for such an address its output is the parent, a different unit from unlace's.
 * When the reference's own name says another address, the judge is told so
 * instead of getting a function to compare with.
 */
function sameFunction(text: string | undefined, address: string, who: string): string | undefined {
  if (!text) return text;
  const head = text.split("\n").find((l) => /\(/.test(l) && !/^\s*\/\//.test(l)) ?? "";
  const named = head.match(/\b(?:sub|FUN)_0*([0-9A-Fa-f]+)\s*\(/)?.[1];
  // Ghidra loads a position-independent ELF at 0x100000, so its names for a PIE are the address plus that.
  const at = parseInt(address, 16);
  if (!named || [at, at + 0x100000].includes(parseInt(named, 16))) return text;
  return `(${who} decompiled ${address} as part of sub_${named.toLowerCase()}, a different function; nothing to compare with)`;
}

/** Every oracle for one case on one build. */
async function evaluate(c: CorpusCase, build: Build, scratch: string, hint?: CheckHint): Promise<{ d: Divergence | null; report: string[] }> {
  if (c.whole) return evaluateProgram(c, build, scratch, hint);
  const out = await decompile(build.artifact, c.binary, c.address);
  const report = [`--- unlace (this build) ---`, out.text];
  if (!out.ok) return { d: failure(out), report: [...report, "", `unlace failed: ${out.error}`] };
  if (c.language === "rust") {
    const bad = await rustParseError(out.text);
    if (bad) {
      report.push("", "--- rustc's parser (rustfmt) on unlace's Rust ---", bad.output);
      return { d: { step: "rust_parse", label: bad.label, pieceIndex: 0, pieceCount: 0, legacyText: null, portText: bad.output.slice(0, 2000), relation: "recompile_fails", legacyLen: 0, portLen: 0, firstDiffByte: 0 }, report };
    }
  }
  const tests = c.exec ? await execCase(build.artifact, c, scratch, SPECS_ENV) : undefined;
  if (tests && tests.status !== "skipped") report.push("", `--- tests ---`, tests.status, tests.detail.slice(0, 1500));
  if (tests?.status === "build_error") return { d: recompileFailure(tests), report };
  if (tests?.status === "pass") {
    const f = await fuzzCase(c, scratch, (dir) => buildUnit(build.artifact, c, dir, SPECS_ENV));
    report.push("", "--- the original and unlace's function on other inputs (fuzz.ts) ---", `${f.status}${f.label ? `: ${f.label}` : ""}`, f.detail.slice(0, 4000));
    if (f.status === "diverges") return { d: fuzzDivergence(f), report };
  }
  const refs = { ida: sameFunction(refText(c.refs?.ida, c.address), c.address, "IDA"), ghidra: sameFunction(refText(c.refs?.ghidra, c.address), c.address, "Ghidra"), extra: extraRefs(c) };
  const v = await judge(ROOT, { source: c.source, context: c.context, language: c.language, compiler: c.compiler, opt: c.opt, tests }, { ...refs, unlace: out.text }, hint);
  report.push("", "--- judge ---", `${v.judgement}: ${v.aspect} / ${v.category}`, v.evidence);
  return { d: divergence(v, tests), report };
}

/** A worker's repro as a case: a production case by id, or a program it wrote, compiled here. A string is the reason it cannot be one. */
async function reproCase(repro: Record<string, unknown>, scratch: string): Promise<CorpusCase | string> {
  if (typeof repro.case_id === "string" && repro.case_id) return caseById(repro.case_id) ?? `no production case ${repro.case_id}`;
  const r = await compileRepro(repro, scratch);
  return r.error ?? r.case!;
}

// ---- a worker's repro: a corpus case, or a program it wrote, compiled here -------

async function compileRepro(repro: Record<string, unknown>, scratch: string): Promise<{ error?: string; case?: CorpusCase }> {
  const lang = repro.rust_source ? "rust" : "c";
  const source = String(repro.rust_source ?? repro.c_source ?? "");
  const fn = String(repro.function ?? "");
  const opt = typeof repro.opt === "string" && /^O[0-3s]$/.test(repro.opt) ? repro.opt : "O2";
  const compiler = lang === "rust" ? "rustc" : repro.compiler === "clang" ? "clang" : "gcc";
  const dir = join(scratch, `repro-${judgeKey([lang, source, fn, compiler, opt])}`);
  mkdirSync(dir, { recursive: true });
  let cc;
  if (lang === "rust") {
    const full = /\bfn\s+main\s*\(/.test(source) ? source : `${source}\n\nfn main() {}\n`;
    writeFileSync(join(dir, "repro.rs"), full);
    const level = opt === "Os" ? "s" : opt.slice(1);
    cc = await run(["rustc", "--edition", "2021", "-C", `opt-level=${level}`, "-g", "-o", "repro", "repro.rs", ...((repro.rustc_flags as string[] | undefined) ?? [])], { cwd: dir });
  } else {
    const full = /\bmain\s*\(/.test(source) ? source : `${source}\n\nint main(void) { return 0; }\n`;
    writeFileSync(join(dir, "repro.c"), full);
    cc = await run([compiler, `-${opt}`, "-g", "-fno-omit-frame-pointer", "-w", "-o", "repro", "repro.c", "-lm"], { cwd: dir });
  }
  if (!cc.ok) return { error: `the repro does not compile:\n${cc.output}` };
  await run(["strip", "-o", "repro.stripped", "repro"], { cwd: dir });
  const nm = await run(["nm", "repro"], { cwd: dir, tail: 100000 });
  const line = nm.output.split("\n").find((l) => l.endsWith(` ${fn}`) && /\s[Tt]\s/.test(l));
  if (!line) return { error: `no function named ${fn} in the compiled repro (C: make it non-static and mark it __attribute__((noinline, noipa)); Rust: #[no_mangle] and #[inline(never)])` };
  const address = `0x${line.split(" ")[0]!.replace(/^0+/, "")}`;
  const binary = join(dir, "repro.stripped");
  return {
    case: {
      id: `repro/${fn}`,
      dataset: "repro",
      binary,
      address,
      function: fn,
      unstripped: join(dir, "repro"),
      language: lang,
      compiler,
      opt,
      source,
      refs: { ida: await idaOne(binary, address) },
      features: {},
    },
  };
}

/** IDA's output for one function of a repro, cached next to the binary. */
async function idaOne(binary: string, address: string): Promise<string | undefined> {
  const out = `${binary}.ida.json`;
  if (!existsSync(out)) {
    const addrs = `${binary}.addrs`;
    writeFileSync(addrs, `${address}\n`);
    await run(["idat", "-A", `-S${INGEST}/dump_ida.py ${addrs} ${out}`, `-L${binary}.ida.log`, binary], { cwd: "/tmp", env: { TVHEADLESS: "1" } });
  }
  return existsSync(out) ? out : undefined;
}

// ---- the target ----------------------------------------------------------------

const cargoEnv = (cache: string) => ({ CARGO_TARGET_DIR: cache });

/** The names of the failing tests in cargo test or tests/cli output. */
function failingTests(output: string): string[] {
  const names = new Set<string>();
  for (const m of output.matchAll(/^test (\S+) \.\.\. FAILED$/gm)) names.add(m[1]!);
  for (const m of output.matchAll(/^\s+FAIL\s+(\S+)/gm)) names.add(`cli:${m[1]}`);
  return [...names];
}

/**
 * Every test binary cargo ran printed its summary: none was killed (a stack overflow, a signal)
 * before it reported all its tests, so its FAILED lines are all of its failures.
 */
function testsCompleted(output: string): boolean {
  return (output.match(/^\s+Running /gm)?.length ?? 0) === (output.match(/^test result: /gm)?.length ?? 0);
}

/**
 * The tests `cmd` fails where the change started: the merge base of `checkout` with main, run
 * once per commit and cached. A change is held to what it newly breaks, not to what its base
 * already breaks; when main has moved on since the worktree was made, a test main has fixed
 * since still counts against the base the change was written on.
 */
async function baseFailures(checkout: string, key: string, cmd: string[], cli = false): Promise<Set<string>> {
  const sha = (await run(["git", "merge-base", "HEAD", "main"], { cwd: checkout, tail: 1 })).output.trim();
  const path = join(ROOT, ".theseus", "test-baseline", sha, `${key}.json`);
  if (existsSync(path)) return new Set(JSON.parse(readFileSync(path, "utf8")) as string[]);
  // A worktree of its own even when ROOT is at the merge base: ROOT may hold uncommitted
  // edits, and a failure they cause is no failure of the base.
  const tree = join(ROOT, ".theseus", "test-baseline", sha, "tree");
  if (!existsSync(tree)) await run(["git", "worktree", "add", "--detach", tree, sha], { cwd: ROOT, tail: 5 });
  const cache = join(ROOT, ".theseus", "cache", "main");
  if (cli) await run(["cargo", "build", "--quiet", "-p", "unlace-cli"], { cwd: tree, env: cargoEnv(cache), tail: 40 });
  const env = cli ? { PYTHONPATH: tree, REPIPE_UNLACE: join(cache, "debug", "unlace") } : cargoEnv(cache);
  const r = await run(cmd, { cwd: tree, env, tail: 200_000 });
  const names = failingTests(r.output);
  mkdirSync(dirname(path), { recursive: true });
  writeFileSync(path, JSON.stringify(names));
  return new Set(names);
}

const target: Target = {
  name: "unlace-vs-ida-ghidra",
  description: `The port is unlace, a decompiler written in Rust (crates/). There is no legacy implementation to match byte for byte. Each production case is one function of a stripped binary from a corpus: generated C (bench), HumanEval and MBPP C functions with their tests, ExeBench functions with input/output examples, real projects with source (DecBench, Assemblage Rust), and the programs installed in /usr/bin (C, C++ and Rust, no source). IDA 9.5's and Ghidra 12.1's outputs for each case, and angr's and RetDec's for some, were computed once.

The oracles, in order: unlace fails on the function (a crash, keyed by its class, e.g. decompile/timeout_in_infertypes); the case has tests and unlace's recompiled C does not build (recompile/<error class>, relation recompile_fails) or fails them (relation tests_fail), or passes them but computes something else than the original function on other inputs a fuzzer generates (relation diverges, step fuzz, the label naming what differed: return_value, buffer_<parameter>, crash, hang, output; the report shows the input and both results; the fuzzer is seeded with the case's tests, so such a divergence reproduces with its production case as the repro); otherwise a judge (a model) reads the source when there is one, the references' outputs and unlace's, and decides whether unlace's output is wrong or worse. It names the defect as an aspect (the step: prototype, control_flow, types, expressions, memory_access, calls, variables, constants) and a category (the piece: a snake_case class such as switch_as_if_chain). unlace prints Rust for a Rust binary; that is not a defect by itself.

local_check decompiles a repro with your build and runs the same oracles, showing you everything. A repro is either a production case (case_id: these corpora are not private, so you may use the cases you are shown) or a program you write: c_source (the function non-static and marked __attribute__((noinline, noipa))) or rust_source (the function #[no_mangle] and #[inline(never)]), compiled, stripped, and also decompiled by IDA 9.5. A repro diverges when the oracles name this thread's aspect and category; it matches when they find nothing.

unlace's own rules apply (AGENTS.md at the repository root): a fix ships without an option; a judgement call ships behind a named option in crates/unlace-decomp/phases.toml. run_tests runs the 675-assertion datatest corpus (cargo test -p unlace-harness --test parity datatests), which pins Ghidra parity, and the unit tests of every crate your change touches; all must stay green. A test that needs a binary of its own keeps its C source in crates/<crate>/tests/fixtures/ and builds it when it runs, as crates/unlace-cli/tests/project_call_declarations.rs does.`,
  paths: {
    legacy: [],
    // unlace's rules: a behavior change also updates its chapter of the live spec.
    port: ["crates/", "docs/spec/"],
    // A test's C source sits beside the fixtures; the test builds the binary when it runs.
    writable: /^(crates\/.*\.(rs|toml)|crates\/[^/]+\/tests\/fixtures\/[^/]+\.c|docs\/spec\/.*\.md)$/,
    code: ["crates/"],
    tests: "tests/",
    fixtures: "theseus/fixtures",
    hidden: ["theseus/harness/", "theseus/ingest/", "theseus.config.ts"],
    memory: "theseus/AGENTS.md",
  },
  build: {
    sources: ["crates", "Cargo.toml", "Cargo.lock"],
    async run(checkout, cacheDir) {
      const r = await run(["cargo", "build", "--quiet", "-p", "unlace-cli"], { cwd: checkout, env: cargoEnv(cacheDir) });
      return { ...r, artifact: join(cacheDir, "debug", "unlace") };
    },
  },
  async test(checkout, cacheDir) {
    // The whole parity suite, as unlace's CI runs it: the datatests and the stage tests.
    const r = await run(["cargo", "test", "-p", "unlace-harness", "--test", "parity"], { cwd: checkout, env: cargoEnv(cacheDir), tail: 400 });
    const lines = r.output.split("\n").filter((l) => /PARITY|FAIL|panicked|error|test result|assert|\[stage\]/.test(l));
    // The unit tests of every crate the change touches: a worker has no shell to run them.
    const changed = await run(["git", "diff", "--name-only", "main...HEAD"], { cwd: checkout, tail: 10000 });
    const dirty = await run(["git", "diff", "--name-only"], { cwd: checkout, tail: 10000 });
    if (!changed.ok || !dirty.ok) return { ok: false, output: `cannot list the changed files:\n${changed.output}\n${dirty.output}` };
    const crates = [...new Set(`${changed.output}\n${dirty.output}`.split("\n").map((p) => p.match(/^crates\/([^/]+)\//)?.[1]).filter((c): c is string => !!c))];
    let ok = r.ok;
    // unlace's CI runs `cargo fmt --all --check` and main passes it, so a touched file must have no
    // difference from rustfmt at all; a worker has no shell to run it.
    const rustFiles = [...new Set(`${changed.output}\n${dirty.output}`.split("\n").filter((p) => p.endsWith(".rs") && existsSync(join(checkout, p))))];
    for (const f of rustFiles) {
      // Through stdin: on a file path rustfmt also checks every module the file declares.
      const mine = await run(["sh", "-c", 'rustfmt --edition 2024 --config style_edition=2024 --check < "$1"', "sh", f], { cwd: checkout, tail: 400 });
      const hunks = mine.output.split("\n").filter((l) => l.startsWith("Diff in")).length;
      if (hunks > 0) {
        ok = false;
        lines.push(`rustfmt: ${f} has ${hunks} differences from rustfmt (CI runs cargo fmt --all --check); lay it out as rustfmt does:`, ...mine.output.split("\n").slice(0, 40));
      }
    }
    // Integration tests spawn other crates' binaries (unlace-cli's run decomp_dbg), which
    // `cargo test -p <crate>` does not build.
    if (crates.length) {
      const bins = await run(["cargo", "build", "--workspace", "--bins"], { cwd: checkout, env: cargoEnv(cacheDir), tail: 400 });
      if (!bins.ok) return { ok: false, output: `cargo build --workspace --bins:\n${bins.output}` };
    }
    // Each touched crate's tests; a test that already fails on main is reported, not held against the change.
    for (const c of crates) {
      const cmd = ["cargo", "test", "-p", c, "--lib", "--tests", "--no-fail-fast"];
      const u = await run(cmd, { cwd: checkout, env: cargoEnv(cacheDir), tail: 200_000 });
      const failed = failingTests(u.output);
      const base = failed.length ? await baseFailures(checkout, `crate-${c}`, cmd) : new Set<string>();
      const fresh = failed.filter((n) => !base.has(n));
      ok &&= u.ok || (failed.length > 0 && fresh.length === 0 && testsCompleted(u.output));
      lines.push(`tests of ${c}:`, ...u.output.split("\n").filter((l) => /FAILED|panicked|test result|assertion|left:|right:|^error/.test(l)).slice(-12));
      if (failed.length > fresh.length) lines.push(`(already failing where this change started, not counted: ${failed.filter((n) => base.has(n)).join(", ")})`);
    }
    // The rest of what unlace's CI checks that a change under crates/ can break: the crate layering, the
    // spec anchors, and the tests/cli probes, which drive the built binary.
    for (const cmd of [["python3", "scripts/check_layers.py"], ["python3", "scripts/check_test_layout.py"], ["python3", "tools/check_spec.py"]]) {
      const s = await run(cmd, { cwd: checkout, tail: 40 });
      ok &&= s.ok;
      if (!s.ok) lines.push(`${cmd.join(" ")}:`, ...s.output.split("\n").slice(-15));
    }
    const bin = await run(["cargo", "build", "--quiet", "-p", "unlace-cli"], { cwd: checkout, env: cargoEnv(cacheDir), tail: 40 });
    const cli = bin.ok
      ? await run(["python3", "-m", "scripts.repipe.clitests"], { cwd: checkout, env: { PYTHONPATH: checkout, REPIPE_UNLACE: join(cacheDir, "debug", "unlace") }, tail: 2000 })
      : bin;
    const cliFailed = failingTests(cli.output);
    const cliBase = cliFailed.length ? await baseFailures(checkout, "tests-cli", ["python3", "-m", "scripts.repipe.clitests"], true) : new Set<string>();
    const cliFresh = cliFailed.filter((n) => !cliBase.has(n));
    // The summary line is printed only when every probe ran.
    ok &&= cli.ok || (cliFailed.length > 0 && cliFresh.length === 0 && /^tests\/cli: \d+\/\d+ passed$/m.test(cli.output));
    lines.push("tests/cli probes:", ...cli.output.split("\n").filter((l) => /FAIL|expected|passed|error/.test(l)).slice(-20));
    if (cliFailed.length > cliFresh.length) lines.push(`(already failing where this change started, not counted: ${cliFailed.filter((n) => cliBase.has(n)).join(", ")})`);
    return { ok, output: lines.slice(-160).join("\n") };
  },
  cases(n, seed, { boost }) {
    return sample(n, seed, boost).map((c) => ({ id: c.id, input: c, features: c.features }));
  },
  async shadow(c: Case, builds: Build[], _side, { root }) {
    const cc = c.input as CorpusCase;
    const scratch = join(root, ".theseus", "tmp");
    mkdirSync(scratch, { recursive: true });
    const divergences = await Promise.all(builds.map(async (build) => (await evaluate(cc, build, scratch)).d));
    return { divergences, external: true, effect: null };
  },
  async check(repro, build, { scratch, hint }) {
    const cc = await reproCase(repro, scratch);
    if (typeof cc === "string") return { match: false, fingerprint: null, report: cc };
    const { d, report } = await evaluate(cc, build, scratch, hint);
    const refs = cc.whole
      ? []
      : [`--- IDA 9.5 ---`, refText(cc.refs?.ida, cc.address) ?? "(not available)", "", `--- Ghidra 12.1 ---`, refText(cc.refs?.ghidra, cc.address) ?? "(not available)", "", ...extraRefs(cc).flatMap((r) => [`--- ${r.label} ---`, r.text, ""])];
    const what = cc.whole ? "the whole program" : `${cc.function ?? "function"} at ${cc.address}`;
    const head = `${cc.id}: ${cc.language}${cc.compiler ? `, ${cc.compiler} -${cc.opt}` : ""}; ${what} of ${cc.binary}`;
    const fp = d ? fingerprint(d) : null;
    return { match: fp === null, fingerprint: fp, report: [head, "", ...(cc.source ? ["--- source ---", cc.source, ""] : []), ...refs, ...report, fingerprintLine(fp)].join("\n") };
  },
  // The reach check: the branch against main on functions with tests, and on one whole program.
  async reach(main, branch, { scratch }) {
    const cases = reachCases();
    const dir = join(ROOT, ".theseus", "reach");
    mkdirSync(dir, { recursive: true });
    const cachePath = join(dir, `${main.id}.json`);
    const mainStatus: Record<string, string> = existsSync(cachePath) ? JSON.parse(readFileSync(cachePath, "utf8")) : {};
    const status = async (build: Build, c: CorpusCase) => (await execCase(build.artifact, c, join(scratch, "reach"), SPECS_ENV)).status;
    await inParallel(cases.filter((c) => !(c.id in mainStatus)), 8, async (c) => {
      mainStatus[c.id] = await status(main, c);
    });
    writeFileSync(cachePath, JSON.stringify(mainStatus));
    const branchStatus: Record<string, string> = {};
    await inParallel(cases, 8, async (c) => {
      branchStatus[c.id] = await status(branch, c);
    });
    const broken = cases.filter((c) => mainStatus[c.id] === "pass" && branchStatus[c.id] !== "pass");
    const fixed = cases.filter((c) => mainStatus[c.id] !== "pass" && branchStatus[c.id] === "pass");
    const count = (s: Record<string, string>) => cases.filter((c) => s[c.id] === "pass").length;
    const lines = [
      `- tests of ${cases.length} functions: main passes ${count(mainStatus)}, the branch ${count(branchStatus)}.`,
      `- newly failing (${broken.length}): ${broken.map((c) => `${c.id} (${branchStatus[c.id]})`).join(", ") || "none"}`,
      `- newly passing (${fixed.length}): ${fixed.map((c) => c.id).join(", ") || "none"}`,
    ];
    // One whole program: which functions print differently, and how.
    const program = process.env.THESEUS_REACH_BINARY ?? "/usr/bin/dmesg";
    if (existsSync(program)) {
      const all = async (build: Build) => {
        const out = join(scratch, `reach-${build.id}.json`);
        mkdirSync(scratch, { recursive: true });
        const cmd = [build.artifact, "decomp_all", program, "--json", "--omit", "line_mappings,variables", "--max-fn-seconds", "60"];
        await run(["sh", "-c", `"$@" > ${out} 2>/dev/null`, "sh", ...cmd], { cwd: "/tmp", env: SPECS_ENV });
        try {
          const fns = JSON.parse(readFileSync(out, "utf8")).functions as { address: number; name: string; code?: string; error?: string }[];
          return new Map(fns.map((f) => [f.address, f]));
        } catch {
          return undefined;
        }
      };
      const mainPath = join(dir, `${main.id}.${basename(program)}.json`);
      const before = existsSync(mainPath) ? new Map<number, { name: string; code?: string; error?: string }>(JSON.parse(readFileSync(mainPath, "utf8"))) : await all(main);
      if (before && !existsSync(mainPath)) writeFileSync(mainPath, JSON.stringify([...before]));
      const after = await all(branch);
      if (before && after) {
        const changed = [...before].filter(([a, f]) => after.has(a) && !f.error && !after.get(a)!.error && f.code !== after.get(a)!.code);
        lines.push(`- ${basename(program)}, every function: ${changed.length} of ${before.size} print differently (functions that failed in either build: ${[...before].filter(([a, f]) => f.error || after.get(a)?.error).length}).`);
        for (const [a, f] of changed.slice(0, 3)) {
          const old = new Set((f.code ?? "").split("\n"));
          const now = new Set((after.get(a)!.code ?? "").split("\n"));
          const minus = [...old].filter((l) => !now.has(l)).slice(0, 4).map((l) => `-${l}`);
          const plus = [...now].filter((l) => !old.has(l)).slice(0, 4).map((l) => `+${l}`);
          lines.push("```diff", `@@ ${f.name}`, ...minus, ...plus, "```");
        }
      }
    }
    return { ok: broken.length === 0, report: lines.join("\n") };
  },
  // Which of unlace's options this case depends on, after D-Helix's rule toggling (USENIX Security 2024):
  // the function decompiled with each option flipped, then, for a case with tests, the tests of each
  // flip that changed the output. An option whose flip removes the defect points at the code at fault.
  async localize(repro, build, { scratch }) {
    const cc = await reproCase(repro, scratch);
    if (typeof cc === "string") return cc;
    if (cc.whole) return "localize works on one function, not a whole program";
    const catalog = JSON.parse((await run([build.artifact, "catalog", "--json"], { cwd: "/tmp", env: SPECS_ENV, tail: 10_000_000 })).output) as { option: string; values: string[]; default: string; summary: string }[];
    const flips = catalog.flatMap((o) => o.values.filter((v) => v !== o.default && /^[\w.-]+$/.test(v)).map((v) => ({ option: o.option, value: v, summary: o.summary })));
    const base = await decompile(build.artifact, cc.binary, cc.address);
    if (!base.ok) return `the function does not decompile on this build: ${base.error}`;
    const changed: { option: string; value: string; summary: string; text: string; tests?: string }[] = [];
    await inParallel(flips, 8, async (f) => {
      const out = await decompile(build.artifact, cc.binary, cc.address, ["--option", f.option, f.value]);
      if (out.ok && out.text !== base.text) changed.push({ ...f, text: out.text });
    });
    const lines = [`${cc.id}: ${flips.length} option values tried; ${changed.length} change this function's output.`];
    const tests = cc.exec ? await execCase(build.artifact, cc, scratch, SPECS_ENV) : undefined;
    if (tests && tests.status !== "skipped") {
      lines.push(`tests with the defaults: ${tests.status}`);
      await inParallel(changed, 6, async (f) => {
        const t = await execCase(build.artifact, cc, scratch, SPECS_ENV, ["--option", f.option, f.value]);
        f.tests = t.status;
      });
    }
    const diffLines = (a: string, b: string) => {
      const before = new Set(a.split("\n"));
      const after = new Set(b.split("\n"));
      return [...[...before].filter((l) => !after.has(l)).slice(0, 3).map((l) => `-${l}`), ...[...after].filter((l) => !before.has(l)).slice(0, 3).map((l) => `+${l}`)];
    };
    // Flips that make the tests pass first, then ones that change their outcome (a skipped run, such as another output language, says nothing).
    const rank = (f: { tests?: string }) => (f.tests === "pass" && tests?.status !== "pass" ? 0 : f.tests && f.tests !== "skipped" && f.tests !== tests?.status ? 1 : 2);
    for (const f of changed.sort((a, b) => rank(a) - rank(b)).slice(0, 25)) {
      const t = f.tests;
      lines.push("", `--option ${f.option} ${f.value}${t ? ` (tests: ${t})` : ""}: ${f.summary.slice(0, 200)}`, ...diffLines(base.text, f.text));
    }
    return lines.join("\n");
  },
  // Every corpus is public (generated code, published datasets, the system's own programs): workers may see a thread's cases.
  ownCases(ids) {
    return ids.map(caseById).filter((c): c is CorpusCase => !!c).map((c) => ({ id: c.id, input: c, features: c.features }));
  },
  repro: {
    schema: {
      case_id: { type: "string", description: "A production case to decompile with your build (one of the ids you were shown). When set, the other fields are ignored." },
      c_source: { type: "string", description: "A complete C file (headers, the function, optionally main). The function must be non-static and marked __attribute__((noinline, noipa))." },
      rust_source: { type: "string", description: "A complete Rust file. The function must be #[no_mangle] and #[inline(never)]; a main is added if missing." },
      rustc_flags: { type: "array", items: { type: "string" }, description: "Extra rustc flags, e.g. [\"-C\", \"relocation-model=pic\"]." },
      function: { type: "string", description: "The function to decompile (for c_source or rust_source)." },
      compiler: { type: "string", enum: ["gcc", "clang"], description: "For c_source. Default gcc." },
      opt: { type: "string", enum: ["O0", "O1", "O2", "O3", "Os"], description: "Default O2." },
    },
    required: [],
  },
};

export default target;
