// GNU coreutils as a dataset whose test is coreutils' own test suite (`coreutils`), after
// SCRIBE (arXiv 2605.02121) and PCodeTrans (arXiv 2603.14855): one function of one program
// is put in the program in place of the original, and the program's tests run.
//
//   bun theseus/ingest/coreutils.ts [--compilers gcc,clang] [--opts O0,O2] [--programs cp,ls,...] [--jobs N]
//                                   [--no-refs | --refs-only] [--refs ida,ghidra] [--ida-jobs N] [--ghidra-jobs N]
//
// The source is /var/cache/distfiles/coreutils-9.11.tar.xz, unpacked under ~/.cache/theseus/sources.
//
// coreutils is configured and built out of tree, under <dataset>/build/<compiler>-<opt>, with each
// compiler at each -O level as position-independent code that keeps semantic interposition (-fPIC;
// clang also -fsemantic-interposition), so every use of a global function goes through its symbol
// and none is inlined or cloned into its callers. The trees stay: the tests run in them.
// The static functions the compiler keeps at -O0 are built global, as torture.ts does, where that
// is safe: no other function of the build and no symbol of the libraries the programs link has the
// name, and the function is not declared inline (a probe build of the unchanged source finds them).
// What is built is that copy of the source, <dataset>/source; such functions' cases have the
// feature was_static.
//
// A program is its link as make ran it: its objects and the archive members the link pulled in,
// joined by `ld -r` into obj/<name>.o (a local symbol whose name another object also has is
// renamed, so each name in it is one symbol), and the link's libraries. bin/ and unstripped/ hold
// that object linked as the target links it. Its tests are those in tests/local.mk's list whose
// print_ver_ (a Perl test: its $prog) names the program; each runs as `make check TESTS=<test>`
// runs it (the tree's theseus-check.sh, made from the Makefile's TESTS_ENVIRONMENT and log
// compilers), in a copy of the build tree made of links whose src/<program> is the program under
// test (exec.ts, SuiteTest). Only the tests that pass as built and run under RUN_LIMIT_S count, and
// they must pass again with the oracle's own link (every candidate weak, none replaced).
//
// A case is one global function of a program other than main. A function several programs link
// (gnulib's, and coreutils' own shared code) belongs to the first of them in PROGRAMS. As in
// torture.ts, a function is kept only when the program reaches it through its symbol: linked with
// a stub that aborts in its place, a test must fail; and only when its own source, built at -O0
// and at -O2, passes in its place: its translation unit with the file-scope variables global and
// every definition but the function weak, so it shares the program's variables.
// A function whose code is the same at two -O levels is kept once, at the lower one.
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, dirname, isAbsolute, join } from "node:path";
import { run } from "theseus";
import { loadDataset, type SuiteTest } from "../harness/corpus.ts";
import { runProgram, runSuiteTest, suiteTree } from "../harness/exec.ts";
import { C23_KEYWORDS, callsOf, codeKey, declaredInline, definedGlobals, definition, destatic, destaticData, functions, mask, place, shapeFeatures } from "./cfunctions.ts";
import { type CorpusCase, datasetDir, pool, type RefJob, references, strip, writeManifest } from "./common.ts";

const SOURCES = process.env.THESEUS_SOURCES ?? join(homedir(), ".cache", "theseus", "sources");
const RELEASE = "coreutils-9.11";
const TARBALL = `/var/cache/distfiles/${RELEASE}.tar.xz`;
const PRISTINE = join(SOURCES, RELEASE);
const DATASET = "coreutils";
/**
 * The programs, those with the most tests first: a function that several programs link is a
 * case of the first of them, so the larger test suites test the shared code.
 */
const PROGRAMS = ["cp", "ls", "rm", "mv", "tail", "printf", "du", "dd", "sort", "chmod", "touch", "split", "date", "ln", "mkdir", "truncate", "env", "wc", "cksum", "stat", "seq", "od", "readlink", "fold", "head", "cut", "csplit", "pr", "expand", "uniq", "numfmt", "basenc"];
/** A test that runs longer than this as built is left out. */
const RUN_LIMIT_S = 20;
/** A case's tests may each run this many times as long as the slowest of them did as built (at least 10 s). */
const TIME_FACTOR = 10;
/** At most this many cases per program, the same functions at every -O level. */
const MAX_CASES_PER_PROGRAM = 8;
/** The -O levels the function's own source is built at for the control: one of them differs from the case's. */
const CONTROL_LEVELS = ["O0", "O2"];
/** make's jobs for one build; two builds run at once. */
const MAKE_JOBS = 4;

type Compiler = "gcc" | "clang";
const OPTS = ["O0", "O1", "O2", "O3"];
/** Every global function goes through its symbol: no inlining or cloning of one into its callers. */
const INTERPOSABLE: Record<Compiler, string[]> = { gcc: ["-fPIC"], clang: ["-fPIC", "-fsemantic-interposition"] };

const dir = datasetDir(DATASET);
/** The source as built: PRISTINE with the static functions that are safe to make global made global. */
const SOURCE = join(dir, "source");
/** In SOURCE: the static functions it made global, one per line. */
const MADE_GLOBAL = "theseus-made-global.txt";

const firstLines = (s: string, n = 4) => s.split("\n").slice(0, n).join("\n");

// ---- the source and its builds ------------------------------------------------------------

/** make's variables for the test harness, printed by `make -f Makefile -f <this>`. */
const PRINT_MK = `theseus-print:
	@:
$(info THESEUS_ENV=$(AM_TESTS_ENVIRONMENT) $(TESTS_ENVIRONMENT))
$(info THESEUS_SH=$(SH_LOG_COMPILER) $(AM_SH_LOG_FLAGS) $(SH_LOG_FLAGS))
$(info THESEUS_PL=$(PL_LOG_COMPILER) $(AM_PL_LOG_FLAGS) $(PL_LOG_FLAGS))
$(info THESEUS_FD=$(AM_TESTS_FD_REDIRECT))
$(info THESEUS_TOP=$(abs_top_builddir))
$(info THESEUS_SRC=$(abs_top_srcdir))
`;

/**
 * The tree's theseus-check.sh: one test, run as `make check TESTS=<test>` runs it (the
 * automake harness's TESTS_ENVIRONMENT and log compiler for the test's extension; its log's
 * directory made first, where a Perl test keeps its temporary files), in the copy of the tree
 * that is its working directory. The tree's path appears only quoted in TESTS_ENVIRONMENT, so
 * it becomes the copy's.
 */
async function writeRunner(tree: string) {
  writeFileSync(join(tree, "theseus-print.mk"), PRINT_MK);
  const r = await run(["make", "-s", "-f", "Makefile", "-f", "theseus-print.mk", "theseus-print"], { cwd: tree, tail: 200 });
  const v = Object.fromEntries([...r.output.matchAll(/^THESEUS_(\w+)=(.*)$/gm)].map((m) => [m[1]!, m[2]!.trim()]));
  if (!r.ok || !v.ENV || v.TOP !== tree) throw new Error(`${tree}: make printed no test harness:\n${r.output}`);
  const env = v.ENV.replaceAll(tree, `'"$top"'`);
  const script = [
    "#!/bin/sh",
    "# One test, as `make check TESTS=$1` runs it, in the copy of the build tree that is the working directory (theseus/ingest/coreutils.ts).",
    `top=$PWD f=$1 tst=${v.SRC}/$1`,
    'mkdir -p "${f%/*}" || exit 99',
    "case $f in",
    `  *.pl) ${env} ${v.PL} "$tst" ${v.FD} ;;`,
    `  *) ${env} ${v.SH} "$tst" ${v.FD} ;;`,
    "esac",
    "",
  ].join("\n");
  writeFileSync(join(tree, "theseus-check.sh"), script);
}

/** Configure `source` in `tree` and build it with `cflags`, unless done before. */
async function configureAndBuild(tree: string, source: string, compiler: Compiler, cflags: string[]) {
  if (existsSync(join(tree, "theseus-check.sh"))) return;
  rmSync(tree, { recursive: true, force: true });
  mkdirSync(tree, { recursive: true });
  const t0 = Date.now();
  // configure by its absolute path: srcdir is then absolute, as the tests need in a copy of the tree.
  const cfg = await run(["nice", "-n", "10", join(source, "configure"), "--disable-nls", `CC=${compiler}`, `CFLAGS=${cflags.join(" ")}`], { cwd: tree, tail: 30 });
  if (!cfg.ok) throw new Error(`${tree}: configure failed:\n${cfg.output}`);
  const mk = await run(["sh", "-c", `nice -n 10 make -j${MAKE_JOBS} V=1 > make.log 2>&1`], { cwd: tree, tail: 30 });
  if (!mk.ok) throw new Error(`${tree}: make failed; see ${join(tree, "make.log")}`);
  await writeRunner(tree);
  console.log(`built ${tree} in ${((Date.now() - t0) / 1000).toFixed(0)} s`);
}

interface Compile {
  cc: string;
  /** The command's flags, without the dependency-tracking ones. */
  flags: string[];
  /** Absolute. */
  source: string;
}

interface BuildLog {
  /** Object (relative to the tree) -> how make compiled it. */
  compiles: Map<string, Compile>;
  /** Program -> its link command's words. */
  links: Map<string, string[]>;
}

/** The compile and link commands in a tree's make.log (make V=1). */
function buildLog(tree: string): BuildLog {
  const compiles = new Map<string, Compile>();
  const links = new Map<string, string[]>();
  for (const line of readFileSync(join(tree, "make.log"), "utf8").split("\n")) {
    const c = line.match(/^(\S+)\s+(.*?)\s+-c -o (\S+\.o) (?:`test -f '([^']+)' \|\| echo '([^']+)'`\S+|(\S+))/);
    if (c) {
      const rel = c[6] ?? (existsSync(join(tree, c[4]!)) ? c[4]! : `${c[5]}${c[4]}`);
      const flags = c[2]!.replace(/-MT \S+|-MF \S+|-MD|-MP/g, "").split(/\s+/).filter(Boolean);
      compiles.set(c[3]!, { cc: c[1]!, flags, source: isAbsolute(rel) ? rel : join(tree, rel) });
      continue;
    }
    const l = line.match(/^(gcc|clang)\s.*\s-o src\/([\w[-]+) /);
    if (l) links.set(l[2]!, line.trim().split(/\s+/));
  }
  return { compiles, links };
}

/**
 * The source with its safe static functions made global, built once from a probe build of
 * PRISTINE at gcc -O0: the static functions the compiler keeps there, not declared inline, whose
 * name no other function of any object and no symbol of the programs' libraries has. It prints
 * how many functions that makes global.
 */
async function prepareSource() {
  if (existsSync(join(SOURCE, "configure"))) return;
  if (!existsSync(PRISTINE)) {
    const t = await run(["tar", "-xJf", TARBALL, "-C", SOURCES], { cwd: SOURCES, tail: 20 });
    if (!t.ok) throw new Error(`unpacking ${TARBALL}:\n${t.output}`);
  }
  const probe = join(dir, "build", "probe");
  await configureAndBuild(probe, PRISTINE, "gcc", ["-O0", ...INTERPOSABLE.gcc]);
  const log = buildLog(probe);
  const local = new Map<string, Set<string>>();
  const count = new Map<string, number>();
  for (const object of log.compiles.keys()) {
    const statics = new Set((await functions(join(probe, object), "LOCAL")).keys());
    local.set(object, statics);
    for (const n of [...statics, ...(await functions(join(probe, object), "GLOBAL")).keys()]) count.set(n, (count.get(n) ?? 0) + 1);
  }
  const libSymbols = new Set<string>();
  const libs = new Set(["-lc", "-lm", ...[...log.links.values()].flat().filter((w) => w.startsWith("-l"))]);
  for (const lib of libs) {
    const so = (await run(["gcc", `-print-file-name=lib${lib.slice(2)}.so`], { cwd: probe })).output.trim();
    // libc.so is a linker script: its symbols are libc.so.6's.
    const file = lib === "-lc" ? (await run(["gcc", "-print-file-name=libc.so.6"], { cwd: probe })).output.trim() : so;
    for (const l of (await run(["nm", "-D", "--defined-only", file], { cwd: probe, tail: 1_000_000 })).output.split("\n")) {
      const name = l.split(/\s+/)[2];
      if (name) libSymbols.add(name.replace(/@.*/, ""));
    }
  }
  const plan = new Map<string, Set<string>>();
  for (const [object, statics] of local) {
    const source = log.compiles.get(object)!.source;
    if (!source.startsWith(`${PRISTINE}/`)) continue;
    const text = readFileSync(source, "latin1");
    const masked = mask(text);
    for (const n of statics) {
      if (n.includes(".") || count.get(n) !== 1 || libSymbols.has(n) || C23_KEYWORDS.has(n) || declaredInline(masked, n)) continue;
      // Defined in a header the file includes: its `static` there would stay.
      if (!definition(text, masked, n)) continue;
      plan.set(source, (plan.get(source) ?? new Set()).add(n));
    }
  }
  const tmp = `${SOURCE}.tmp`;
  rmSync(tmp, { recursive: true, force: true });
  // Timestamps kept, or make would run automake again.
  cpSync(PRISTINE, tmp, { recursive: true, preserveTimestamps: true });
  // The names whose `static` destatic found and dropped (one a macro writes keeps it).
  const global: string[] = [];
  for (const [source, names] of plan) {
    const file = join(tmp, source.slice(PRISTINE.length + 1));
    const text = readFileSync(file, "latin1");
    const before = mask(text);
    const out = destatic(text, before, names);
    const after = mask(out);
    const declared = (m: string, n: string) => new RegExp(`\\bstatic\\b[^;{}()=]*?\\b${n}\\s*\\(`).test(m);
    global.push(...[...names].filter((n) => declared(before, n) && !declared(after, n)));
    writeFileSync(file, out, "latin1");
  }
  writeFileSync(join(tmp, MADE_GLOBAL), `${global.sort().join("\n")}\n`);
  console.log(`static functions made global: ${global.length} in ${plan.size} files`);
  rmSync(SOURCE, { recursive: true, force: true });
  renameSync(tmp, SOURCE);
  rmSync(probe, { recursive: true, force: true });
}

/** The tests in tests/local.mk's list that name `program`: print_ver_'s list, or a Perl test's $prog. */
function testsOf(program: string): string[] {
  const mk = readFileSync(join(SOURCE, "tests", "local.mk"), "utf8");
  const list = mk.slice(mk.indexOf("\nall_tests ="), mk.indexOf("\n\n", mk.indexOf("\nall_tests =")));
  return [...list.matchAll(/tests\/\S+\.(?:sh|pl)\b/g)]
    .map((m) => m[0])
    .filter((test) => {
      const text = readFileSync(join(SOURCE, test), "latin1");
      const named = test.endsWith(".pl") ? [...text.matchAll(/\bmy \$prog\s*=\s*['"]([^'"]+)['"]/g)].map((m) => m[1]!) : [...text.matchAll(/^\s*print_ver_\s+(.*)$/gm)].flatMap((m) => m[1]!.trim().split(/\s+/));
      return named.includes(program);
    });
}

// ---- a program ----------------------------------------------------------------------------------

interface Job {
  program: string;
  compiler: Compiler;
  opt: string;
  tree: string;
  /** The binary's file name, unique in the dataset. */
  name: string;
}

interface Link {
  /** The objects of the link in order, relative to the tree: the program's own, then the archive members it pulled in. */
  inputs: string[];
  /** The link's libraries and options, for the target's link. */
  ldflags: string[];
  /** Each global function and the input that defines it. */
  defines: Map<string, string>;
}

/** The program's link as make ran it: what it linked and with what. */
async function linkOf(tree: string, log: BuildLog, program: string, work: string): Promise<Link> {
  const words = log.links.get(program);
  if (!words) throw new Error(`${tree}: no link of src/${program} in make.log`);
  const map = join(work, `${program}.map`);
  const out = words.indexOf("-o");
  const r = await run([...words.slice(0, out), "-o", join(work, `${program}.linked`), ...words.slice(out + 2), `-Wl,-Map=${map}`], { cwd: tree, tail: 30 });
  if (!r.ok) throw new Error(`${tree}: relinking src/${program} failed:\n${r.output}`);
  const inputs = words.slice(out + 2).filter((w) => w.endsWith(".o"));
  // The tree's archives, named relative to it; the system's are libraries of the link.
  for (const m of readFileSync(map, "utf8").matchAll(/^([^/\s]\S*\.a)\(([^)\s]+\.o)\)/gm)) {
    const member = [...log.compiles.keys()].filter((o) => o.startsWith(`${dirname(m[1]!)}/`) && basename(o) === m[2]);
    if (member.length !== 1) throw new Error(`${tree}: ${m[1]}(${m[2]}) is ${member.length} objects`);
    if (!inputs.includes(member[0]!)) inputs.push(member[0]!);
  }
  const defines = new Map<string, string>();
  for (const input of inputs) for (const fn of (await functions(join(tree, input), "GLOBAL")).keys()) defines.set(fn, input);
  const ldflags = ["-pie", ...words.slice(1).filter((w) => /^-(l|L|Wl,|pthread)/.test(w))];
  return { inputs, ldflags, defines };
}

/** The local function and data symbols of an object. */
async function localSymbols(object: string): Promise<string[]> {
  const r = await run(["readelf", "-sW", object], { cwd: tmpdir(), tail: 1_000_000 });
  return r.output.split("\n").flatMap((l) => l.match(/^\s*\d+:\s+[0-9a-f]+\s+\S+\s+(?:FUNC|OBJECT)\s+LOCAL\s+\w+\s+\w+\s+(\S+)$/)?.[1] ?? []);
}

/**
 * The link's inputs joined into one object by `ld -r`: a local symbol whose name an earlier input
 * or any input's global symbol has is renamed in a copy of its input, so the object's every name
 * is one symbol (the target finds a callee or global by name). Returns each input's renames.
 */
async function joinInputs(tree: string, link: Link, out: string, work: string): Promise<Map<string, Map<string, string>>> {
  const globals = new Set<string>();
  for (const input of link.inputs) for (const g of await definedGlobals(join(tree, input))) globals.add(g);
  const seen = new Set<string>();
  const renames = new Map<string, Map<string, string>>();
  const files: string[] = [];
  for (const [i, input] of link.inputs.entries()) {
    const locals = await localSymbols(join(tree, input));
    const renamed = new Map(locals.filter((n) => globals.has(n) || seen.has(n)).map((n) => [n, `${n}.in${i}`] as const));
    for (const n of locals) seen.add(n);
    renames.set(input, renamed);
    if (!renamed.size) {
      files.push(join(tree, input));
      continue;
    }
    const copy = join(work, `in${i}.o`);
    const oc = await run(["objcopy", ...[...renamed].map(([a, b]) => `--redefine-sym=${a}=${b}`), join(tree, input), copy], { cwd: work, tail: 20 });
    if (!oc.ok) throw new Error(`objcopy ${input}:\n${oc.output}`);
    files.push(copy);
  }
  const ld = await run(["ld", "-r", "-o", out, ...files], { cwd: work, tail: 20 });
  if (!ld.ok) throw new Error(`ld -r for ${out}:\n${ld.output}`);
  return renames;
}

/** Each case with its code's key, for keeping one of several -O levels that compiled a function alike. */
type Built = { cases: { c: CorpusCase; code: string }[]; dropped: Map<string, string[]>; candidates: string[]; skip?: undefined } | { skip: string; detail?: string };

async function build(job: Job, owner: Map<string, string>, madeGlobal: Set<string>): Promise<Built> {
  const { program, compiler, opt, tree } = job;
  const work = mkdtempSync(join(tmpdir(), "theseus-coreutils-"));
  try {
    const log = buildLog(tree);
    const link = await linkOf(tree, log, program, work);
    const files = {
      binary: join(dir, "bin", job.name),
      unstripped: join(dir, "unstripped", job.name),
      object: join(dir, "obj", `${job.name}.o`),
    };
    for (const f of Object.values(files)) mkdirSync(dirname(f), { recursive: true });
    const object = join(work, "program.o");
    const renames = await joinInputs(tree, link, object, work);
    const exe = join(work, "program");
    const ld = await run(["cc", "-o", exe, object, ...link.ldflags], { cwd: work, tail: 20 });
    if (!ld.ok) return { skip: "link", detail: firstLines(ld.output) };

    // The tests that pass with the program as make built it.
    const all = testsOf(program);
    const asBuilt: SuiteTest = { object, ldflags: link.ldflags, tree, program: `src/${program}`, runner: join(tree, "theseus-check.sh"), tests: all, timeout_ms: RUN_LIMIT_S * 1000 };
    const copy = suiteTree(asBuilt, join(work, "as-built"), join(tree, "src", program));
    const passing: string[] = [];
    let slowest = 0;
    for (const test of all) {
      const t0 = Date.now();
      const r = await runSuiteTest(asBuilt, copy, test);
      const seconds = (Date.now() - t0) / 1000;
      if (r.status === 0) {
        passing.push(test);
        slowest = Math.max(slowest, seconds);
      }
    }
    if (!passing.length) return { skip: "no_passing_test" };

    if (!(await strip(exe, join(work, "stripped")))) return { skip: "strip" };
    // In place by rename, so a reader of the dataset (a run, a Ghidra import) never sees half a file;
    // a program built anew drops its references.
    if (place(join(work, "stripped"), files.binary)) for (const tool of ["ida", "ghidra", "angr", "retdec"]) rmSync(join(dir, "refs", `${job.name}.${tool}.json`), { force: true });
    place(object, files.object);
    place(exe, files.unstripped);
    const symbols = new Map((await run(["nm", "--defined-only", exe], { cwd: work, tail: 1_000_000 })).output.split("\n").flatMap((l) => {
      const m = l.match(/^([0-9a-f]+)\s+[TW]\s+(\S+)$/);
      return m ? [[m[2]!, `0x${m[1]!.replace(/^0+(?=.)/, "")}`] as const] : [];
    }));
    const exec: SuiteTest = { ...asBuilt, object: files.object, tests: passing, timeout_ms: Math.max(10_000, Math.ceil(slowest * TIME_FACTOR * 1000)) };
    const asCase = (fn: string) => ({ id: `${DATASET}/${job.name}/${fn}`, dataset: DATASET, binary: files.binary, address: symbols.get(fn) ?? "", function: fn, unstripped: files.unstripped, language: "c" as const, exec, features: {} });
    // The unit at another -O level calls what the program's build inlined (gnulib's extern inline
    // functions, like mbbuf_get_char at gcc -O2): the tree's archives define them.
    const archives = log.links.get(program)!.filter((w) => w.endsWith(".a")).map((w) => (isAbsolute(w) ? w : join(tree, w)));
    const controlCase = (fn: string) => ({ ...asCase(fn), exec: { ...exec, ldflags: [...archives, ...(exec.ldflags ?? [])] } });

    const dropped = new Map<string, string[]>();
    const drop = (k: string, fn: string) => dropped.set(k, [...(dropped.get(k) ?? []), `${job.name}:${fn}`]);
    const candidates: { fn: string; size: number }[] = [];
    for (const [fn, size] of await functions(object, "GLOBAL")) {
      if (fn === "main" || owner.get(fn) !== program) continue;
      if (C23_KEYWORDS.has(fn)) drop("named_like_a_c23_keyword", fn);
      else candidates.push({ fn, size });
    }
    if (!candidates.length) return { skip: "no_global_function" };
    // The same functions at every -O level, whatever order the link put them in.
    const order = (fn: string) => createHash("sha256").update(fn).digest("hex");
    candidates.sort((a, b) => (order(a.fn) < order(b.fn) ? -1 : 1));

    // The oracle's own link, every candidate weak and none replaced, passes the tests.
    const weak = await runProgram(asCase(candidates[0]!.fn), join(work, "weak"), [], candidates.slice(1).map((c) => `--weaken-symbol=${c.fn}`));
    if (weak.status !== "pass") return { skip: "relink_fails", detail: weak.detail };

    // The function's translation unit built at another -O level, its file-scope variables global
    // and the input's renames applied, every global but `fn` weak: the program's own definitions
    // win, its copies of the unit's variables made global for it, and only `fn` comes from the copy.
    const controls = new Map<string, Promise<{ object: string; globals: string[] } | undefined>>();
    const controlObject = async (level: string, fn: string) => {
      const input = link.defines.get(fn)!;
      const key = `${input}\0${level}`;
      let built = controls.get(key);
      if (!built) {
        built = (async () => {
          const { cc, flags, source } = log.compiles.get(input)!;
          const text = readFileSync(source, "latin1");
          const unit = `control-${input.replaceAll("/", "_").replace(/\.o$/, "")}`;
          const src = join(work, `${unit}.c`);
          writeFileSync(src, destaticData(text, mask(text)), "latin1");
          const o = join(work, `${unit}-${level}.o`);
          const levelFlags = flags.map((f) => (/^-O/.test(f) ? `-${level}` : f));
          const r = await run([cc, ...levelFlags, "-iquote", dirname(source), "-c", src, "-o", o], { cwd: tree, tail: 20 });
          if (!r.ok) return undefined;
          const renamed = renames.get(input)!;
          if (renamed.size) await run(["objcopy", ...[...renamed].map(([a, b]) => `--redefine-sym=${a}=${b}`), o], { cwd: work, tail: 20 });
          return { object: o, globals: [...(await definedGlobals(o))] };
        })();
        controls.set(key, built);
      }
      const all = await built;
      if (!all) return undefined;
      const out = join(work, `control-${level}-${fn}.o`);
      const others = all.globals.filter((s) => s !== fn);
      // Its constructors would run a second time.
      const ctors = [".init_array", ".fini_array", ".ctors", ".dtors"].flatMap((s) => [`--remove-section=${s}`, `--remove-section=.rela${s}`]);
      await run(["objcopy", ...others.map((s) => `--weaken-symbol=${s}`), ...ctors, all.object, out], { cwd: work, tail: 20 });
      return { object: out, globalize: others.map((s) => `--globalize-symbol=${s}`) };
    };

    const cases: { c: CorpusCase; code: string }[] = [];
    for (const { fn, size } of candidates) {
      if (cases.length === MAX_CASES_PER_PROGRAM) {
        drop("over_the_cap_per_program", fn);
        continue;
      }
      if (!symbols.has(fn)) {
        drop("no_symbol", fn);
        continue;
      }
      const input = link.defines.get(fn)!;
      const found = await sourceOf(log.compiles.get(input)!, fn, tree, work);
      if (!found) {
        drop("no_definition_found", fn);
        continue;
      }
      // Callers in other units may have inlined it (gnulib's extern inline functions): their calls do not reach the swapped one.
      if (declaredInline(mask(found.body), fn)) {
        drop("declared_inline", fn);
        continue;
      }
      // A stub that aborts in the function's place must make a test fail.
      const stubDir = join(work, `stub-${fn}`);
      mkdirSync(stubDir, { recursive: true });
      writeFileSync(join(stubDir, "stub.c"), `void ${fn}(void) { __builtin_abort(); }\n`);
      const sc = await run(["cc", "-c", "-fPIC", "-w", join(stubDir, "stub.c"), "-o", join(stubDir, "stub.o")], { cwd: stubDir, tail: 20 });
      if (!sc.ok) {
        drop("stub_build", fn);
        continue;
      }
      const stubbed = await runProgram(asCase(fn), stubDir, [join(stubDir, "stub.o")]);
      rmSync(stubDir, { recursive: true, force: true });
      if (stubbed.status !== "fail") {
        drop(stubbed.status === "pass" ? "not_reached_through_symbol" : `stub_${stubbed.status}`, fn);
        continue;
      }
      // The function's own source, built at other -O levels, must pass in its place: the tests
      // then check what the function computes, not its code.
      let failsAt: string | undefined;
      for (const level of CONTROL_LEVELS) {
        const o = await controlObject(level, fn);
        const controlDir = join(work, `control-${level}-${fn}`);
        const r = o ? await runProgram(controlCase(fn), controlDir, [o.object], o.globalize) : undefined;
        rmSync(controlDir, { recursive: true, force: true });
        if (r?.status !== "pass") {
          failsAt = r ? `source_fails_in_place_at_${level}` : `source_does_not_build_at_${level}`;
          break;
        }
      }
      if (failsAt) {
        drop(failsAt, fn);
        continue;
      }
      const features = {
        dataset_coreutils: true,
        from_coreutils: true,
        [`coreutils_${input.startsWith("src/") ? "src" : "lib"}`]: true,
        lang_c: true,
        [`compiler_${compiler}`]: true,
        [`opt_${opt}`]: true,
        ...shapeFeatures(found.body, fn, size, await callsOf(exe, fn)),
        ...(madeGlobal.has(fn) ? { was_static: true } : {}),
        has_exec: true,
      };
      const c: CorpusCase = { ...asCase(fn), compiler, opt, size, source: found.body, context: found.context, features };
      cases.push({ c, code: await codeKey(join(tree, input), fn) });
    }
    return { cases, dropped, candidates: candidates.map((c) => c.fn) };
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
}

/**
 * The function's definition in its translation unit's source, or in the preprocessed unit when a
 * macro writes it; the context is the file's text just before it (the judge reads 3000 characters).
 */
async function sourceOf(compile: Compile, fn: string, tree: string, work: string): Promise<{ body: string; context: string } | undefined> {
  const where = compile.source.startsWith(`${SOURCE}/`) ? `${RELEASE}/${compile.source.slice(SOURCE.length + 1)}` : basename(compile.source);
  const src = readFileSync(compile.source, "latin1");
  const def = definition(src, mask(src), fn);
  if (def) return { body: src.slice(def.start, def.end), context: `/* ${where}, before the function */\n${before(src, def.start)}` };
  const pre = join(work, "pre.i");
  const r = await run([compile.cc, ...compile.flags, "-E", "-P", compile.source, "-o", pre], { cwd: tree, tail: 20 });
  if (!r.ok) return undefined;
  const text = readFileSync(pre, "latin1");
  const d = definition(text, mask(text), fn);
  return d ? { body: text.slice(d.start, d.end), context: `/* ${where}, preprocessed, before the function */\n${before(text, d.start)}` } : undefined;
}

/** The whole lines of `text` in the 3000 characters before `at`. */
const before = (text: string, at: number) => text.slice(text.indexOf("\n", Math.max(0, at - 3000)) + 1, at).trim();

// ---- main ---------------------------------------------------------------------------------

function flag(name: string): string | undefined {
  const i = process.argv.indexOf(name);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

const cases = process.argv.includes("--refs-only") ? loadDataset(DATASET) : await buildAll();
if (!process.argv.includes("--no-refs")) await addReferences();

async function buildAll(): Promise<CorpusCase[]> {
  const compilers = (flag("--compilers") ?? "gcc,clang").split(",") as Compiler[];
  const opts = (flag("--opts") ?? "O0,O2").split(",");
  if (opts.some((o) => !OPTS.includes(o))) throw new Error(`--opts takes ${OPTS.join(",")}`);
  const programs = flag("--programs")?.split(",") ?? PROGRAMS;
  await prepareSource();
  const madeGlobal = new Set(readFileSync(join(SOURCE, MADE_GLOBAL), "utf8").split("\n").filter(Boolean));
  const trees = compilers.flatMap((compiler) => opts.map((opt) => ({ compiler, opt, tree: join(dir, "build", `${compiler}-${opt}`) })));
  await pool(trees, 2, (t) => configureAndBuild(t.tree, SOURCE, t.compiler, [`-${t.opt}`, ...INTERPOSABLE[t.compiler]]));

  // In each tree, each function belongs to the first of all PROGRAMS that links it.
  const owners = new Map<string, Map<string, string>>();
  for (const { tree } of trees) {
    const work = mkdtempSync(join(tmpdir(), "theseus-coreutils-"));
    const log = buildLog(tree);
    const owner = new Map<string, string>();
    for (const p of PROGRAMS) for (const fn of (await linkOf(tree, log, p, work)).defines.keys()) if (!owner.has(fn)) owner.set(fn, p);
    owners.set(tree, owner);
    rmSync(work, { recursive: true, force: true });
  }

  const jobs: Job[] = programs.flatMap((program) => trees.map(({ compiler, opt, tree }) => ({ program, compiler, opt, tree, name: `${program}-${compiler}-${opt}` })));
  const t0 = Date.now();
  let done = 0;
  const results = await pool(jobs, Number(flag("--jobs") ?? 6), async (job) => {
    const r = await build(job, owners.get(job.tree)!, madeGlobal);
    console.log(`${++done}/${jobs.length} ${job.name}: ${r.skip !== undefined ? `skipped, ${r.skip}` : `${r.cases.length} cases`} (${((Date.now() - t0) / 1000).toFixed(0)} s)`);
    return r;
  });

  // One case per function and code: the lowest -O level of the ones that compiled it alike.
  const seen = new Set<string>();
  const cases: CorpusCase[] = [];
  let duplicates = 0;
  const skips = new Map<string, Job[]>();
  const dropped = new Map<string, string[]>();
  const candidates = { global: 0, madeGlobal: 0 };
  results.forEach((r, i) => {
    const job = jobs[i]!;
    if (r.skip !== undefined) {
      skips.set(r.skip, [...(skips.get(r.skip) ?? []), job]);
      if (r.detail) console.log(`skip ${job.name}: ${r.skip}\n  ${firstLines(r.detail, 8).replaceAll("\n", "\n  ")}`);
      return;
    }
    for (const fn of r.candidates) candidates[madeGlobal.has(fn) ? "madeGlobal" : "global"]++;
    for (const [k, fns] of r.dropped) dropped.set(k, [...(dropped.get(k) ?? []), ...fns]);
    for (const { c, code } of r.cases) {
      const key = `${job.compiler}\0${c.function}\0${code}`;
      if (seen.has(key)) {
        duplicates++;
        continue;
      }
      seen.add(key);
      cases.push(c);
    }
  });
  // Only the cases' programs stay.
  const kept = new Set(cases.map((c) => basename(c.binary)));
  for (const [sub, ext] of [["bin", ""], ["unstripped", ""], ["obj", ".o"], ["refs", ".ida.json"], ["refs", ".ghidra.json"], ["refs", ".addrs"]] as const) {
    if (!existsSync(join(dir, sub))) continue;
    for (const f of readdirSync(join(dir, sub))) if (f.endsWith(ext) && !kept.has(f.slice(0, f.length - ext.length))) rmSync(join(dir, sub, f), { force: true });
  }
  attachReferences(cases);

  const count = new Map<string, number>();
  for (const c of cases) count.set(`${c.compiler} ${c.opt}`, (count.get(`${c.compiler} ${c.opt}`) ?? 0) + 1);
  const withCases = new Set(cases.map((c) => c.id.split("/")[1]!.replace(/-(gcc|clang)-O\d$/, "")));
  console.log(`\n${cases.length} cases from ${kept.size} programs (${withCases.size} of ${programs.length} names: ${[...withCases].sort().join(" ")}); ${duplicates} more were the same code at a higher -O level`);
  console.log(`  functions tried, in their programs' builds: ${candidates.global} global in the source, ${candidates.madeGlobal} static made global`);
  console.log(`  cases: ${cases.filter((c) => !c.features.was_static).length} of global functions, ${cases.filter((c) => c.features.was_static).length} of static functions made global (was_static)`);
  for (const [k, n] of [...count].sort()) console.log(`  ${k}: ${n}`);
  for (const [k, list] of [...skips].sort()) console.log(`  program skipped, ${k}: ${list.length} (${list.map((j) => j.name).join(", ")})`);
  for (const [k, fns] of [...dropped].sort()) console.log(`  function dropped, ${k}: ${fns.length} (${fns.slice(0, 8).join(", ")}${fns.length > 8 ? ", …" : ""})`);
  console.log(`manifest: ${writeManifest(DATASET, cases)}`);
  return cases;
}

/** The references on disk for each case. */
function attachReferences(cases: CorpusCase[]) {
  for (const c of cases) {
    const [ida, ghidra] = ["ida", "ghidra"].map((tool) => join(dir, "refs", `${basename(c.binary)}.${tool}.json`));
    c.refs = { ...(existsSync(ida!) ? { ida } : {}), ...(existsSync(ghidra!) ? { ghidra } : {}) };
  }
}

async function addReferences() {
  const tools = (flag("--refs") ?? "ida,ghidra").split(",");
  const binaries = new Map<string, string[]>();
  for (const c of cases) binaries.set(c.binary, [...(binaries.get(c.binary) ?? []), c.address]);
  const refJobs: RefJob[] = [...binaries].map(([binary, addresses]) => ({ binary, addresses }));
  const t0 = Date.now();
  const timed = async (label: string, p: Promise<unknown>) => {
    await p;
    console.log(`${label} done in ${((Date.now() - t0) / 60000).toFixed(1)} min`);
  };
  const ghidraRuns = Number(flag("--ghidra-jobs") ?? 2);
  await Promise.all([
    ...(tools.includes("ghidra") ? Array.from({ length: ghidraRuns }, (_, k) => timed(`Ghidra ${k + 1}/${ghidraRuns}`, references(DATASET, refJobs.filter((_, i) => i % ghidraRuns === k), { ida: false }))) : []),
    ...(tools.includes("ida") ? [timed("IDA", references(DATASET, refJobs, { ghidra: false, idaParallel: Number(flag("--ida-jobs") ?? 4) }))] : []),
  ]);
  // Every reference on disk, whichever run made it, on the manifest as it is now: IDA and
  // Ghidra may run as separate processes.
  const latest = loadDataset(DATASET);
  attachReferences(latest);
  console.log(`references: ${latest.filter((c) => c.refs?.ida).length} cases with IDA, ${latest.filter((c) => c.refs?.ghidra).length} with Ghidra, of ${latest.length}`);
  console.log(`manifest: ${writeManifest(DATASET, latest)}`);
}
