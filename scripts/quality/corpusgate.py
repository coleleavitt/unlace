"""The corpus output gate: per-function text counters against a pinned baseline, and A/B deltas.

tools/semantic/run.py --corpus --metrics-json writes one record per function of tests/corpus:
{config, case, function, flag_vars, empty_blocks, dead_stores, leaked_temps, register_carriers,
raw_stack_accesses, gotos, arity_mismatch, lines, src_lines}. Every counter is lower-is-better. This
module compares two such documents (or a document and tests/corpus/metrics.toml):

  check    fail when any gated counter of a function rose against the baseline, or a baselined
           function vanished; report the ones that fell so a commit can re-pin them
  compare  the per-function delta between two runs (an option's off arm and on arm), worst first
  pin      write the baseline TOML from a document

Gated: the six text counters, gotos and arity_mismatch, per function. Reported but not gated per
function: lines (a printed line more or less is not a defect); the lines-per-source-line ratio of each
config is gated with a tolerance instead. Ported from the archived master's xtask/src/corpus
(OutputMetrics, report, baseline check; issue #1300).
"""
from __future__ import annotations

import argparse
import json
import sys
import tomllib
from pathlib import Path

GATED = ("flag_vars", "empty_blocks", "dead_stores", "leaked_temps", "register_carriers",
         "raw_stack_accesses", "gotos", "arity_mismatch")
REPORTED = GATED + ("lines",)
RATIO_TOLERANCE = 0.02
HEADER = (
    "# Per-function text counters of the corpus (tests/corpus) on the pinned compilers, written by\n"
    "# 'python3 -m scripts.quality.corpusgate pin'. Lower is better for every value. Re-pin only in a\n"
    "# commit that says why; a counter that rose is a regression, not a new baseline.\n"
)


def key(record: dict) -> str:
    return "%s %s.%s" % (record["config"], record["case"], record["function"])


def load(path: str | Path) -> dict[str, dict[str, int]]:
    """{"<config> <case>.<function>": {counter: value}} from a --metrics-json document or a pinned TOML."""
    path = Path(path)
    if path.suffix == ".toml":
        with open(path, "rb") as f:
            return {k: dict(v) for k, v in tomllib.load(f).get("function", {}).items()}
    return {key(r): {k: v for k, v in r.items() if k in REPORTED + ("src_lines",)} for r in json.loads(path.read_text())}


def dump_toml(metrics: dict[str, dict[str, int]]) -> str:
    out = [HEADER]
    for k in sorted(metrics):
        out.append("[function.%s]" % json.dumps(k))
        out += ["%s = %d" % (name, metrics[k][name]) for name in sorted(metrics[k])]
        out.append("")
    return "\n".join(out)


def ratio(metrics: dict[str, dict[str, int]], config: str) -> float | None:
    """Printed lines per source line over every function of the config that has a source."""
    rows = [m for k, m in metrics.items() if k.startswith(config + " ") and m.get("src_lines")]
    src = sum(m["src_lines"] for m in rows)
    return sum(m["lines"] for m in rows) / src if src else None


def delta(base: dict, cur: dict) -> list[tuple[str, str, int, int]]:
    """(function, counter, before, after) for every counter that differs, in function order."""
    out = []
    for k in sorted(base.keys() & cur.keys()):
        for name in REPORTED:
            if name in base[k] and name in cur[k] and base[k][name] != cur[k][name]:
                out.append((k, name, base[k][name], cur[k][name]))
    return out


def check(base: dict, cur: dict) -> tuple[list[str], list[str]]:
    """(failures, notes): a gated counter that rose, a function gone, a ratio past the tolerance;
    and the counters that fell and the functions the baseline does not know."""
    failures, notes = [], []
    for k in sorted(base.keys() - cur.keys()):
        failures.append("MISSING %s: in the baseline, not in this run" % k)
    for k, name, before, after in delta(base, cur):
        if name in GATED and after > before:
            failures.append("REGRESSED %s %s: %d -> %d" % (k, name, before, after))
        elif name in GATED:
            notes.append("IMPROVED %s %s: %d -> %d (re-pin with the pin command)" % (k, name, before, after))
    for k in sorted(cur.keys() - base.keys()):
        notes.append("NEW %s (pin it with the pin command)" % k)
    for config in sorted({k.split(" ", 1)[0] for k in base}):
        before, after = ratio(base, config), ratio(cur, config)
        if before and after and after > before * (1 + RATIO_TOLERANCE):
            failures.append("REGRESSED %s lines per source line: %.3f -> %.3f (tolerance %d%%)"
                            % (config, before, after, RATIO_TOLERANCE * 100))
    return failures, notes


def compare(a: dict, b: dict, top: int = 20) -> str:
    """A text report of what moved from run A to run B: totals per counter, and the biggest movers."""
    rows = delta(a, b)
    lines = ["%d functions in both runs, %d counter changes" % (len(a.keys() & b.keys()), len(rows))]
    for name in REPORTED:
        moved = [(k, x, y) for k, n, x, y in rows if n == name]
        better = sum(1 for _, x, y in moved if y < x)
        lines.append("  %-18s better %-4d worse %-4d net %+d" % (name, better, len(moved) - better,
                                                             sum(y - x for _, x, y in moved)))
    ranked = sorted(rows, key=lambda r: -abs(r[3] - r[2]))[:top]
    if ranked:
        lines.append("largest changes (before -> after):")
        lines += ["  %-48s %-18s %d -> %d" % r for r in ranked]
    return "\n".join(lines) + "\n"


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="python3 -m scripts.quality.corpusgate", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("check", help="gate a run against the pinned baseline")
    p.add_argument("--baseline", default="tests/corpus/metrics.toml")
    p.add_argument("current", help="a --metrics-json document")
    p = sub.add_parser("compare", help="per-function delta between two runs")
    p.add_argument("a")
    p.add_argument("b")
    p.add_argument("--top", type=int, default=20)
    p = sub.add_parser("pin", help="write the baseline TOML from a run")
    p.add_argument("current")
    p.add_argument("--out", default="tests/corpus/metrics.toml")
    args = ap.parse_args(argv)
    if args.cmd == "check":
        failures, notes = check(load(args.baseline), load(args.current))
        for line in failures + notes:
            print(line)
        print("CORPUS GATE FAIL" if failures else "CORPUS GATE OK")
        return 1 if failures else 0
    if args.cmd == "compare":
        sys.stdout.write(compare(load(args.a), load(args.b), args.top))
        return 0
    Path(args.out).write_text(dump_toml(load(args.current)))
    print("wrote %s" % args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
