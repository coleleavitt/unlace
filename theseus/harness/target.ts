// unlace against IDA 9.5 and Ghidra 12.1, with a model as the comparison.
//
// A case is one function from the bench: generated C compiled by gcc or clang
// at -O0 or -O2, stripped. The references' outputs were computed once and are
// stored next to the bench; only unlace runs on every build. There is no byte
// oracle: a judge (a model) reads the source and all three outputs and says
// whether unlace's output is wrong or worse, naming the defect as an aspect
// and a category. That pair is the fingerprint.
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { AGENT_MODEL, answerWithTool, fingerprint, fingerprintLine, run, type Build, type Case, type CheckHint, type Divergence, type Target } from "theseus";

const BENCH = "/tmp/theseus-decomp/bench";
/** The project root (this file is theseus/harness/target.ts): the judge's cache and the known categories live under its .theseus/. */
const ROOT = join(import.meta.dir, "..", "..");
const JUDGE_MODEL = process.env.THESEUS_JUDGE_MODEL ?? AGENT_MODEL;

interface BenchCase {
  id: string;
  compiler: string;
  opt: string;
  function: string;
  address: string;
  binary: string;
  source: string;
  features: Record<string, boolean>;
}

interface Verdict {
  judgement: "unlace_wrong" | "unlace_worse" | "comparable" | "unlace_better";
  aspect: string;
  category: string;
  evidence: string;
}

const ASPECTS = ["prototype", "control_flow", "types", "expressions", "memory_access", "calls", "variables", "constants"];

function loadJson(path: string): Record<string, string> {
  return existsSync(path) ? JSON.parse(readFileSync(path, "utf8")) : {};
}

function references(binary: string, address: string): { ida?: string; ghidra?: string } {
  const base = join(BENCH, "refs", binary.split("/").pop()!);
  return { ida: loadJson(`${base}.ida.json`)[address], ghidra: loadJson(`${base}.ghidra.json`)[address] };
}

async function decompile(unlace: string, binary: string, address: string): Promise<{ ok: boolean; text: string }> {
  // A kept build may come from a worktree that is gone, and unlace finds its specs through the checkout it was built in.
  const r = await run([unlace, "decompile", binary, address, "--addr", "--max-fn-seconds", "60"], { cwd: "/tmp", tail: 400, env: { UNLACE_SPECS: join(ROOT, "specs") } });
  return { ok: r.ok && r.output.trim() !== "", text: r.output };
}

// ---- the judge ---------------------------------------------------------------

const SYSTEM = `You compare decompiler outputs for one function against its original C source. The decompiler under test is unlace; the references are IDA 9.5 (Hex-Rays) and Ghidra 12.1. Decide whether unlace's output is worse than it should be, judged against the source and against the best reference, and name the single most important defect.

unlace is "unlace_wrong" when its C computes something different from the source: a wrong condition, constant or operand, a lost or extra side effect, a signedness or width error that changes results, a missing or extra parameter that changes meaning.
unlace is "unlace_worse" when it is correct but clearly less faithful than the best reference: lost structure (a switch as an if-chain when a reference recovered the switch, loops as gotos), types a reference got right (a pointer as an integer, a struct field as a raw offset, a float as an integer), lost parameters or return values, noise casts or temporaries that obscure the code.
Naming, the spelling of a type of the same size and kind (int, int4, __int64 of the right width), formatting and equivalent expressions are not defects. If unlace is as good as the best reference, answer "comparable", or "unlace_better" when it is clearly better.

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
  return [...out.entries()].slice(0, 60).map(([k, v]) => `- ${k}: ${v}`);
}

async function judge(root: string, c: { source: string; compiler: string; opt: string }, outputs: { ida?: string; ghidra?: string; unlace: string }, hint?: CheckHint): Promise<Verdict> {
  const target = hint?.fingerprint ? `${hint.fingerprint.step}/${hint.fingerprint.piece}` : "";
  const key = judgeKey([c.source, c.compiler, c.opt, outputs.ida ?? "", outputs.ghidra ?? "", outputs.unlace, target]);
  const cachePath = join(root, ".theseus", "judge-cache.jsonl");
  if (existsSync(cachePath)) {
    for (const line of readFileSync(cachePath, "utf8").split("\n").filter(Boolean)) {
      const e = JSON.parse(line);
      if (e.key === key) return e.verdict;
    }
  }
  const known = knownCategories(root);
  const user = `Source (compiled with ${c.compiler} -${c.opt}, then stripped):
\`\`\`c
${c.source}
\`\`\`

IDA 9.5:
\`\`\`c
${outputs.ida ?? "(not available)"}
\`\`\`

Ghidra 12.1:
\`\`\`c
${outputs.ghidra ?? "(not run)"}
\`\`\`

unlace (under test):
\`\`\`c
${outputs.unlace}
\`\`\`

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

function divergence(v: Verdict): Divergence | null {
  if (v.judgement !== "unlace_wrong" && v.judgement !== "unlace_worse") return null;
  return {
    step: v.aspect,
    label: v.category,
    pieceIndex: 1,
    pieceCount: 1,
    legacyText: null,
    portText: v.evidence,
    relation: v.judgement === "unlace_wrong" ? "judged_wrong" : "judged_worse",
    legacyLen: 0,
    portLen: 0,
    firstDiffByte: 0,
  };
}

function failure(text: string): Divergence {
  return { step: "decompile", label: "error", pieceIndex: 0, pieceCount: 0, legacyText: null, portText: text.slice(0, 2000), relation: "crash", legacyLen: -1, portLen: -1, firstDiffByte: -1 };
}

// ---- a worker's repro: C it wrote, compiled here ------------------------------

async function compileRepro(repro: Record<string, unknown>, scratch: string): Promise<{ error?: string; binary?: string; address?: string; source: string; compiler: string; opt: string }> {
  const source = String(repro.c_source ?? "");
  const fn = String(repro.function ?? "");
  const compiler = repro.compiler === "clang" ? "clang" : "gcc";
  const opt = typeof repro.opt === "string" && /^O[0-3s]$/.test(repro.opt) ? repro.opt : "O2";
  const dir = join(scratch, `repro-${judgeKey([source, fn, compiler, opt])}`);
  mkdirSync(dir, { recursive: true });
  const full = /\bmain\s*\(/.test(source) ? source : `${source}\n\nint main(void) { return 0; }\n`;
  writeFileSync(join(dir, "repro.c"), full);
  const cc = await run([compiler, `-${opt}`, "-g", "-fno-omit-frame-pointer", "-w", "-o", "repro", "repro.c", "-lm"], { cwd: dir });
  if (!cc.ok) return { error: `the repro does not compile:\n${cc.output}`, source, compiler, opt };
  await run(["strip", "-o", "repro.stripped", "repro"], { cwd: dir });
  const nm = await run(["nm", "repro"], { cwd: dir, tail: 100000 });
  const line = nm.output.split("\n").find((l) => l.endsWith(` ${fn}`) && /\s[Tt]\s/.test(l));
  if (!line) return { error: `no function named ${fn} in the compiled repro (make it non-static, and mark it __attribute__((noinline, noipa)))`, source, compiler, opt };
  return { binary: join(dir, "repro.stripped"), address: `0x${line.split(" ")[0]!.replace(/^0+/, "")}`, source, compiler, opt };
}

async function idaOne(binary: string, address: string): Promise<string | undefined> {
  const out = `${binary}.${address}.ida.json`;
  if (!existsSync(out)) {
    const addrs = `${binary}.addrs`;
    writeFileSync(addrs, `${address}\n`);
    await run(["idat", "-A", `-S${BENCH}/dump_ida.py ${addrs} ${out}`, `-L${binary}.ida.log`, binary], { cwd: "/tmp", env: { TVHEADLESS: "1" } });
  }
  return existsSync(out) ? JSON.parse(readFileSync(out, "utf8"))[address] : undefined;
}

// ---- the target ----------------------------------------------------------------

const cargoEnv = (cache: string) => ({ CARGO_TARGET_DIR: cache });

const target: Target = {
  name: "unlace-vs-ida-ghidra",
  description: `The port is unlace, a decompiler written in Rust (crates/). There is no legacy implementation to match byte for byte. Instead, each production case is one function of a C program, compiled by gcc or clang at -O0 or -O2 and stripped, and decompiled by unlace, IDA 9.5 and Ghidra 12.1. A judge (a model) reads the original source and the three outputs and decides whether unlace's output is wrong (it computes something different from the source) or worse (correct but less faithful than the best reference). It names the defect as an aspect (the step: prototype, control_flow, types, expressions, memory_access, calls, variables, constants) and a category (the piece: a snake_case class such as switch_as_if_chain). That pair is the fingerprint; the relation is judged_wrong or judged_worse.

local_check compiles a C program you write (c_source, with the function you name non-static and marked __attribute__((noinline, noipa))), strips it, decompiles the function with your build of unlace and with IDA 9.5, and asks the judge, showing you everything. A repro diverges when the judge names this thread's aspect and category; it matches when the judge finds unlace comparable or better.

unlace's own rules apply (AGENTS.md at the repository root): a fix ships without an option; a judgement call ships behind a named option in crates/unlace-decomp/phases.toml. run_tests runs the 675-assertion datatest corpus (cargo test -p unlace-harness --test parity datatests), which pins Ghidra parity, and the unit tests of every crate your change touches; all must stay green.`,
  paths: {
    legacy: [],
    // unlace's rules: a behavior change also updates its chapter of the live spec.
    port: ["crates/", "docs/spec/"],
    writable: /^(crates\/.*\.(rs|toml)|docs\/spec\/.*\.md)$/,
    code: ["crates/"],
    tests: "tests/",
    fixtures: "theseus/fixtures",
    hidden: ["theseus/harness/", "theseus.config.ts"],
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
    const r = await run(["cargo", "test", "-p", "unlace-harness", "--test", "parity", "datatests"], { cwd: checkout, env: cargoEnv(cacheDir), tail: 400 });
    const lines = r.output.split("\n").filter((l) => /PARITY|FAIL|panicked|error|test result|assert/.test(l));
    // The unit tests of every crate the change touches: a worker has no shell to run them.
    const changed = await run(["git", "diff", "--name-only", "main...HEAD"], { cwd: checkout, tail: 10000 });
    const dirty = await run(["git", "diff", "--name-only"], { cwd: checkout, tail: 10000 });
    const crates = [...new Set(`${changed.output}\n${dirty.output}`.split("\n").map((p) => p.match(/^crates\/([^/]+)\//)?.[1]).filter((c): c is string => !!c))];
    let ok = r.ok;
    for (const c of crates) {
      const u = await run(["cargo", "test", "-p", c, "--lib"], { cwd: checkout, env: cargoEnv(cacheDir), tail: 400 });
      ok &&= u.ok;
      lines.push(`unit tests of ${c}:`, ...u.output.split("\n").filter((l) => /FAILED|panicked|test result|assertion|left:|right:/.test(l)).slice(-12));
    }
    return { ok, output: lines.slice(-60).join("\n") };
  },
  cases(n, seed, { boost }) {
    const all: BenchCase[] = readFileSync(join(BENCH, "manifest.jsonl"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
    let x = seed >>> 0 || 1;
    const rand = () => ((x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296);
    const shuffled = all.map((c) => [rand(), c] as const).sort((a, b) => a[0] - b[0]).map(([, c]) => c);
    const picked = new Set<BenchCase>();
    for (const stratum of boost) {
      for (const c of shuffled.filter((c) => stratum.every((f) => c.features[f]) && !picked.has(c)).slice(0, 3)) picked.add(c);
    }
    return [...picked, ...shuffled.filter((c) => !picked.has(c))].slice(0, n).map((c) => ({ id: c.id, input: c, features: c.features }));
  },
  async shadow(c: Case, builds: Build[]) {
    const b = c.input as BenchCase;
    const refs = references(b.binary, b.address);
    const outputs = await Promise.all(builds.map((build) => decompile(build.artifact, b.binary, b.address)));
    const divergences: (Divergence | null)[] = [];
    for (const out of outputs) {
      if (!out.ok) {
        divergences.push(failure(out.text));
        continue;
      }
      const v = await judge(ROOT, b, { ...refs, unlace: out.text });
      divergences.push(divergence(v));
    }
    return { divergences, external: true, effect: null };
  },
  async check(repro, build, { scratch, hint }) {
    const r = await compileRepro(repro, scratch);
    if (r.error) return { match: false, fingerprint: null, report: r.error };
    const [unl, ida] = await Promise.all([decompile(build.artifact, r.binary!, r.address!), idaOne(r.binary!, r.address!)]);
    const lines = [`compiled with ${r.compiler} -${r.opt}; ${String(repro.function)} at ${r.address}`, "", "--- IDA 9.5 ---", ida ?? "(IDA failed)", "", "--- unlace (this build) ---", unl.text];
    let d: Divergence | null;
    if (!unl.ok) {
      d = failure(unl.text);
      lines.push("", "unlace failed on this function");
    } else {
      const v = await judge(ROOT, r, { ida, unlace: unl.text }, hint);
      d = divergence(v);
      lines.push("", `--- judge ---`, `${v.judgement}: ${v.aspect} / ${v.category}`, v.evidence);
    }
    const fp = d ? fingerprint(d) : null;
    lines.push(fingerprintLine(fp));
    return { match: fp === null, fingerprint: fp, report: lines.join("\n") };
  },
  // The bench is generated, not customer data: workers may see a thread's cases.
  ownCases(ids) {
    const all: BenchCase[] = readFileSync(join(BENCH, "manifest.jsonl"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
    return all.filter((c) => ids.includes(c.id)).map((c) => ({ id: c.id, input: c, features: c.features }));
  },
  repro: {
    schema: {
      c_source: { type: "string", description: "A complete C file (headers, the function, optionally main). The function must be non-static and marked __attribute__((noinline, noipa))." },
      function: { type: "string", description: "The function to decompile." },
      compiler: { type: "string", enum: ["gcc", "clang"], description: "Default gcc." },
      opt: { type: "string", enum: ["O0", "O1", "O2", "O3", "Os"], description: "Default O2." },
    },
    required: ["c_source", "function"],
  },
};

export default target;
