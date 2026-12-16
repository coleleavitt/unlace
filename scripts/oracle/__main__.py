"""python3 -m scripts.oracle <command> -- see docs/oracle.md.

  ida      decompile the corpus with Hex-Rays (idalib) into <out>/<binary>/ida.json
  run      score one unlace build (and the IDA output, once) into the oracle database
  diff     the merge gate: BASE vs HEAD unlace runs against tests/oracle/thresholds.toml
  report   unlace vs IDA per metric; --write-summary updates tests/oracle/summary.toml
"""
from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

from scripts.quality import corpus, db, runner

from . import oracle

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_THRESHOLDS = ROOT / "tests" / "oracle" / "thresholds.toml"
DEFAULT_SUMMARY = ROOT / "tests" / "oracle" / "summary.toml"


def _cache() -> Path:
    return corpus.default_root() / "oracle"


def _select(args) -> list[dict]:
    filters = {"unit": set(args.unit or []), "compiler": set(args.compiler or []),
               "opt": {o.lstrip("-") for o in args.opt or []}, "arch": set(args.arch or [])}
    bins = corpus.binaries(args.corpus, filters)
    bins = [b for b in bins if b.get("mode") == "exe"] if args.exe_only else bins
    if args.limit:
        bins = bins[:args.limit]
    if not bins:
        raise SystemExit(f"no built binaries in {args.corpus} match the filters")
    return bins


def _corpus_args(p: argparse.ArgumentParser) -> None:
    p.add_argument("--corpus", type=Path, default=corpus.default_root() / "corpus" / "corpus.json")
    p.add_argument("--unit", action="append")
    p.add_argument("--compiler", action="append")
    p.add_argument("--opt", action="append")
    p.add_argument("--arch", action="append")
    p.add_argument("--limit", type=int, default=0)
    p.add_argument("--all-modes", dest="exe_only", action="store_false",
                   help="include relocatable objects (default: linked executables only)")


def _emit(doc, out: Path | None = None) -> None:
    text = json.dumps(doc, indent=1, default=str)
    if out:
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(text + "\n")
    else:
        print(text)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="python3 -m scripts.oracle", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("ida", help="Hex-Rays every corpus binary")
    _corpus_args(p)
    p.add_argument("--out", type=Path, default=_cache() / "ida")
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--timeout", type=int, default=600, help="seconds per binary")
    p.add_argument("--unlace", help="unlace binary for `idb export-sqlite` (default: found like scripts.quality)")

    p = sub.add_parser("run", help="score an unlace build (and IDA once) into the database")
    _corpus_args(p)
    p.add_argument("--db", type=Path, default=_cache() / "oracle.sqlite")
    p.add_argument("--ida", type=Path, default=_cache() / "ida", help="output of `ida`")
    p.add_argument("--label", required=True)
    p.add_argument("--unlace")
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--timeout", type=int, default=1800)
    p.add_argument("--max-fn-seconds", type=int, default=60)
    p.add_argument("--no-ida", action="store_true", help="skip ingesting the IDA side")
    p.add_argument("--no-project", dest="project", action="store_false",
                   help="skip the recompile check")

    p = sub.add_parser("diff", help="the merge gate")
    p.add_argument("--db", type=Path, default=_cache() / "oracle.sqlite")
    p.add_argument("base")
    p.add_argument("head")
    p.add_argument("--thresholds", type=Path, default=DEFAULT_THRESHOLDS)
    p.add_argument("--json", type=Path, help="write the full result here")
    p.add_argument("--markdown", type=Path, help="append a table here (e.g. $GITHUB_STEP_SUMMARY)")

    p = sub.add_parser("report", help="unlace vs IDA")
    p.add_argument("--db", type=Path, default=_cache() / "oracle.sqlite")
    p.add_argument("--run", required=True, help="unlace run id or label")
    p.add_argument("--ida-run", default="ida", help="IDA run id or label (default: newest 'ida')")
    p.add_argument("--write-summary", nargs="?", const=DEFAULT_SUMMARY, type=Path)
    p.add_argument("--corpus-note", default="scripts/quality corpus.toml, synthetic programs")

    args = ap.parse_args(argv)

    if args.cmd == "ida":
        bins = _select(args)
        exe = None
        try:
            exe = runner.unlace_bin(args.unlace)
        except SystemExit:
            pass
        result = oracle.decompile_with_ida(bins, args.out, args.jobs, args.timeout, exe)
        _emit(result)
        return 1 if result["failed"] else 0

    con = oracle.connect(args.db)
    if args.cmd == "run":
        bins = _select(args)
        out = {}
        if not args.no_ida:
            out["ida_run"] = oracle.ingest_ida(con, bins, args.ida, "ida")
        out["unlace_run"] = runner.score_run(
            con, bins, args.label, [], exe=args.unlace, jobs=args.jobs, timeout=args.timeout,
            max_fn_seconds=args.max_fn_seconds, project=args.project, corpus=str(args.corpus))
        _emit(out)
        return 0
    if args.cmd == "diff":
        result = oracle.gate(con, args.base, args.head, oracle.load_thresholds(args.thresholds))
        if args.json:
            _emit(result, args.json)
        if args.markdown:
            with open(args.markdown, "a") as fh:
                fh.write(oracle.markdown(result))
        print(oracle.markdown(result))
        return 0 if result["passed"] else 1
    if args.cmd == "report":
        cmp = oracle.vs_ida(con, args.run, args.ida_run)
        if args.write_summary:
            args.write_summary.parent.mkdir(parents=True, exist_ok=True)
            args.write_summary.write_text(oracle.summary_toml(cmp, args.corpus_note))
            print(f"[oracle] wrote {args.write_summary}", file=sys.stderr)
        _emit(cmp)
        return 0
    return 2


if __name__ == "__main__":
    sys.exit(main())
