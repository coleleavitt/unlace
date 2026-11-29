"""Relink-check the reduction candidates in this directory (one unit each).

Run from the repository root: python3 tests/reduce/run.py [--unlace BIN]
Each candidate is a standalone program; every defined non-main function is a function under test.
"""
import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT))

from scripts.quality import relink, runner  # noqa: E402


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--unlace", default=None)
    ap.add_argument("--work", default="/tmp/reduce-work")
    args = ap.parse_args()
    here = Path(__file__).resolve().parent
    cands = sorted(here.glob("cand_*.c"))
    doc = {"_dir": str(here), "matrix": {"cflags": []}, "program": [
        {"name": c.stem, "sources": [c.name]} for c in cands]}
    unlace = runner.unlace_bin(args.unlace)
    for c in cands:
        rows = relink.relink_unit(doc, c.stem, "gcc", "O2", unlace, str(ROOT / "specs"),
                                  Path(args.work) / c.stem)
        counts = {}
        for r in rows:
            counts[r["outcome"]] = counts.get(r["outcome"], 0) + 1
        print(c.stem, json.dumps(counts))
        for r in rows:
            if r["outcome"] != "pass":
                print("   ", r["function"], r["outcome"], r["detail"][-160:])


if __name__ == "__main__":
    main()
