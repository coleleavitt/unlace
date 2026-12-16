"""Run the CLI regression probes in tests/cli/ as a gate.

Each case is a probe document (``scripts/clitests/probe.py``) asserting the FIXED behaviour of
one `unlace` invocation, so a case passes exactly when its probe passes. Every case targets an
in-repo fixture, so this runs with no dataset and is safe in CI.
`PYTHONPATH=. python3 -m scripts.clitests` is the entry point; `$UNLACE_BIN` picks the binary.
"""
from __future__ import annotations

import argparse
import json
import os
import sys

from .. import paths
from . import probe


def cases_dir():
    return paths.repo_root() / "tests" / "cli"


def cases(directory=None):
    d = directory or cases_dir()
    if not os.path.isdir(str(d)):
        return []
    return [os.path.join(str(d), f) for f in sorted(os.listdir(str(d))) if f.endswith(".json")]


def vendorable(p):
    """Can CI, which has no dataset, run this probe? Returns (bool, reason)."""
    if not isinstance(p, dict):
        return False, "not a probe"
    t = p.get("target")
    if not t:
        blob = json.dumps([p.get("cmd"), p.get("cwd"), p.get("env")])
        if "{{BIN}}" in blob:
            return False, "no target, but the command substitutes {{BIN}}"
        return True, "no binary target"
    src = t.get("binary_source")
    if src != "in-repo":
        return False, ("target.binary_source is %r, not 'in-repo' -- CI has no dataset, so "
                       "vendor the binary into the repo first" % (src,))
    rel = t.get("in_repo_path")
    if not rel:
        return False, "binary_source is 'in-repo' but in_repo_path is unset"
    abs_p = paths.repo_root() / rel
    if not abs_p.is_file():
        return False, "in_repo_path does not exist: %s" % abs_p
    want = t.get("binary_sha256")
    if want and probe.sha256_file(abs_p) != want:
        return False, "in-repo target %s does not match target.binary_sha256" % rel
    return True, "in-repo target %s" % rel


def run_one(path, reps=None):
    """(name, ok, verdict_or_error). A probe here asserts the FIXED behaviour, so ok == passed."""
    name = os.path.basename(path)[:-5]
    try:
        with open(path) as fh:
            doc = json.load(fh)
    except (OSError, ValueError) as exc:
        return name, False, {"error": "unreadable: %s" % exc}

    # Refuse rather than skip: a dataset-backed probe here would pass on a developer's box
    # and fail in CI, which is worse than not having the test.
    ok, why = vendorable(doc)
    if not ok:
        return name, False, {"error": "%s -- this corpus must run without the dataset" % why}
    rel = (doc.get("target") or {}).get("in_repo_path")
    ctx = {"work": str(paths.repo_root())}
    if rel:
        ctx["bin"] = os.path.join(str(paths.repo_root()), rel)
    if reps:
        doc = dict(doc)
        doc["repeat"] = max(int(doc.get("repeat") or 1), int(reps))
    try:
        v = probe.check(doc, ctx)
    except Exception as exc:
        return name, False, {"error": "%s: %s" % (type(exc).__name__, exc)}
    return name, bool(v.get("passed")) and not v.get("flaky"), v


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python -m scripts.clitests")
    ap.add_argument("--dir", default=None)
    ap.add_argument("--reps", type=int, default=None)
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--name", action="append", default=[])
    args = ap.parse_args(argv)

    found = cases(args.dir)
    if args.name:
        found = [p for p in found if os.path.basename(p)[:-5] in args.name]
    if not found:
        print("tests/cli: no cases matched", file=sys.stderr)
        return 1

    rows, failed = [], 0
    for p in found:
        name, ok, v = run_one(p, args.reps)
        rows.append({"name": name, "ok": ok,
                     "error": v.get("error"), "flaky": v.get("flaky"),
                     "clauses": [c for c in (v.get("clauses") or []) if not c.get("ok")]})
        if not ok:
            failed += 1
        if not args.json:
            print("  %-6s %s%s" % ("ok" if ok else "FAIL", name,
                                   "" if ok else "  <- %s" % (v.get("error") or "clause failed")))
            if not ok:
                for c in rows[-1]["clauses"][:4]:
                    print("         %s expected %s actual %s"
                          % (c.get("clause"), c.get("expected"), c.get("actual")))

    if args.json:
        print(json.dumps({"total": len(rows), "failed": failed, "cases": rows}, indent=2,
                         default=str))
    else:
        print("tests/cli: %d/%d passed" % (len(rows) - failed, len(rows)))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
