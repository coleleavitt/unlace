// The generated bench (theseus/bench/build.ts): 240 functions of generated C,
// gcc and clang at -O0 and -O2, with IDA's and Ghidra's outputs already computed.
//   bun theseus/ingest/bench.ts            (BENCH: the bench builder's --out, default .theseus/bench)
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { type CorpusCase, writeManifest } from "./common.ts";

const BENCH = process.env.BENCH ?? ".theseus/bench";

interface BenchCase {
  id: string;
  compiler: string;
  opt: string;
  function: string;
  address: string;
  binary: string;
  unstripped: string;
  source: string;
  features: Record<string, boolean>;
}

const rows: BenchCase[] = readFileSync(join(BENCH, "manifest.jsonl"), "utf8").split("\n").filter(Boolean).map((l) => JSON.parse(l));
const cases: CorpusCase[] = rows.map((b) => {
  const base = join(BENCH, "refs", b.binary.split("/").pop()!);
  return {
    id: `bench/${b.id}`,
    dataset: "bench",
    binary: b.binary,
    address: b.address,
    function: b.function,
    unstripped: b.unstripped,
    language: "c",
    compiler: b.compiler,
    opt: b.opt,
    source: b.source,
    refs: { ida: existsSync(`${base}.ida.json`) ? `${base}.ida.json` : undefined, ghidra: existsSync(`${base}.ghidra.json`) ? `${base}.ghidra.json` : undefined },
    features: { ...b.features, dataset_bench: true, lang_c: true, [`compiler_${b.compiler}`]: true, [`opt_${b.opt}`]: true },
  };
});
console.log(`${writeManifest("bench", cases)}: ${cases.length} cases`);
