// Functions of the programs installed in /usr/bin: real compiler output with no
// source, so they are judged against IDA and Ghidra only, and they catch what
// needs no oracle (a crash, a timeout, a goto a reference does not need).
//
//   bun theseus/ingest/usrbin.ts            # sample, copy, list, references
//   USRBIN_PER_LANG="c=120,cpp=40,rust=40" USRBIN_FUNCS="c=12,cpp=16,rust=24" bun theseus/ingest/usrbin.ts
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { run } from "theseus";
import { type CorpusCase, datasetDir, pool, references, writeManifest } from "./common.ts";

const DATASET = "usrbin";
const SRC = process.env.USRBIN_DIR ?? "/usr/bin";
const UNLACE = process.env.UNLACE ?? "unlace";
const MAX_BYTES = 40 << 20;
const SEED = Number(process.env.USRBIN_SEED ?? 7);

function parseCounts(spec: string | undefined, fallback: Record<string, number>): Record<string, number> {
  const out = { ...fallback };
  for (const part of spec?.split(",") ?? []) {
    const [k, v] = part.split("=");
    if (k && v) out[k.trim()] = Number(v);
  }
  return out;
}
const PER_LANG = parseCounts(process.env.USRBIN_PER_LANG, { c: 120, cpp: 40, rust: 40, go: 10 });
const FUNCS = parseCounts(process.env.USRBIN_FUNCS, { c: 12, cpp: 16, rust: 24, go: 16 });

let x = SEED >>> 0 || 1;
const rand = () => (x = (Math.imul(x, 1103515245) + 12345) >>> 0) / 4294967296;
const shuffle = <T>(xs: T[]) => xs.map((c) => [rand(), c] as const).sort((a, b) => a[0] - b[0]).map(([, c]) => c);

type Lang = "c" | "cpp" | "rust" | "go";

function language(bytes: Buffer, needed: string): Lang {
  if (bytes.includes("rust_begin_unwind") || /\/rustc\/[0-9a-f]{40}/.test(bytes.toString("latin1"))) return "rust";
  if (bytes.includes("Go build ID:")) return "go";
  if (/libstdc\+\+|libc\+\+/.test(needed)) return "cpp";
  return "c";
}

const SKIP = new Set(["_DT_INIT", "_DT_FINI", "_init", "_fini", "_start", "deregister_tm_clones", "register_tm_clones", "__do_global_dtors_aux", "frame_dummy"]);
/**
 * The bytes from the entry point that hold the C runtime's startup code: _start and crtstuff's
 * functions up to frame_dummy, which starts at 0xe0 and is too small to be sampled. The program's
 * own functions can start right after frame_dummy, at 0xe9.
 */
const CRT_BYTES = 0xe0;


/** The entry point (`e_entry`) of a 64-bit ELF. */
function elfEntry(path: string): number {
  return Number(readFileSync(path).readBigUInt64LE(24));
}

async function main() {
  const dir = datasetDir(DATASET);
  const binDir = join(dir, "bin");
  mkdirSync(binDir, { recursive: true });

  // 1. Every x86-64 ELF program, one per content (uutils installs one binary under many names).
  const seen = new Map<string, { name: string; lang: Lang; size: number }>();
  for (const name of readdirSync(SRC).sort()) {
    const path = join(SRC, name);
    let st;
    try {
      st = statSync(path);
    } catch {
      continue;
    }
    if (!st.isFile() || st.size > MAX_BYTES || st.size < 4096) continue;
    let bytes: Buffer;
    try {
      bytes = readFileSync(path);
    } catch {
      continue; // setuid programs such as crontab are not readable
    }
    if (bytes.readUInt32BE(0) !== 0x7f454c46 || bytes[4] !== 2 || bytes.readUInt16LE(18) !== 0x3e) continue;
    const hash = new Bun.CryptoHasher("sha1").update(bytes).digest("hex");
    if (seen.has(hash)) continue;
    const dyn = await run(["readelf", "-dW", path], { cwd: dir, tail: 200 });
    seen.set(hash, { name, lang: language(bytes, dyn.output), size: st.size });
  }
  const byLang = new Map<Lang, { name: string; lang: Lang; size: number }[]>();
  for (const b of seen.values()) byLang.set(b.lang, [...(byLang.get(b.lang) ?? []), b]);
  for (const [lang, bins] of byLang) console.log(`${lang}: ${bins.length} distinct programs`);

  const chosen = [...byLang.entries()].flatMap(([lang, bins]) => shuffle(bins).slice(0, PER_LANG[lang] ?? 0));

  // 2. A frozen copy of each chosen program (an update must not change a case under its references), and its functions.
  const cases: CorpusCase[] = [];
  await pool(chosen, 6, async (b) => {
    const copy = join(binDir, b.name);
    if (!existsSync(copy)) copyFileSync(join(SRC, b.name), copy);
    const proc = Bun.spawn([UNLACE, "functions", copy, "--json"], { stdout: "pipe", stderr: "pipe" });
    const stdout = await new Response(proc.stdout).text();
    await proc.exited;
    let funcs: { name: string; address_hex: string; size: number }[] = [];
    try {
      funcs = JSON.parse(stdout).functions ?? [];
    } catch {
      console.log(`${b.name}: no function list`);
      return;
    }
    // The C runtime's startup code the linker puts at the entry point (_start, then crtstuff's
    // deregister_tm_clones, register_tm_clones, __do_global_dtors_aux, frame_dummy) is not the
    // program's, and the references disagree on it (IDA reads deregister_tm_clones' leftover rax
    // as a return).
    const entry = elfEntry(copy);
    const usable = funcs.filter((f) => {
      const offset = parseInt(f.address_hex, 16) - entry;
      return f.size >= 48 && !SKIP.has(f.name) && !(offset >= 0 && offset < CRT_BYTES);
    });
    const buckets = { small: usable.filter((f) => f.size < 256), medium: usable.filter((f) => f.size >= 256 && f.size < 2048), large: usable.filter((f) => f.size >= 2048 && f.size < 32768) };
    const want = FUNCS[b.lang] ?? 12;
    const picked = [
      ...shuffle(buckets.small).slice(0, Math.ceil(want * 0.3)),
      ...shuffle(buckets.medium).slice(0, Math.ceil(want * 0.5)),
      ...shuffle(buckets.large).slice(0, Math.ceil(want * 0.2)),
    ].slice(0, want);
    for (const f of picked) {
      const size = f.size < 256 ? "small" : f.size < 2048 ? "medium" : "large";
      cases.push({
        id: `${DATASET}/${b.name}/${f.address_hex}`,
        dataset: DATASET,
        binary: copy,
        address: f.address_hex,
        language: b.lang,
        size: f.size,
        features: { [`dataset_${DATASET}`]: true, [`lang_${b.lang}`]: true, [`size_${size}`]: true },
      });
    }
  });
  cases.sort((a, b) => a.id.localeCompare(b.id));
  writeManifest(DATASET, cases);
  console.log(`${cases.length} functions from ${chosen.length} programs; references next`);

  // 3. IDA and Ghidra once per program, for the sampled functions.
  const jobs = chosen
    .map((b) => ({ binary: join(binDir, b.name), addresses: cases.filter((c) => c.binary === join(binDir, b.name)).map((c) => c.address) }))
    .filter((j) => j.addresses.length);
  const started = Date.now();
  const refs = await references(DATASET, jobs, { idaParallel: 4 });
  for (const c of cases) c.refs = refs.get(c.binary);
  writeManifest(DATASET, cases);
  const withIda = cases.filter((c) => c.refs?.ida).length;
  const withGhidra = cases.filter((c) => c.refs?.ghidra).length;
  console.log(`references in ${Math.round((Date.now() - started) / 1000)} s: IDA ${withIda}, Ghidra ${withGhidra} of ${cases.length}`);
}

await main();
