"""Recompile-and-run equivalence for the corpus (tests/corpus, scripts/quality/corpus.toml).

For every program and every function under test (the defined, non-static, non-main functions
of the -O0 build of the program's sources):

1. the program is built at -O0 with every such function weakened, and run; its exit status and
   stdout are the reference;
2. the same sources are built at the chosen optimisation level, unstripped but without DWARF,
   and "unlace decomp_all --header" decompiles the functions from that image;
3. each exported function is compiled alone with the project's header and tools/semantic's
   shim.h and vector.h, linked over the weak -O0 object, run, and compared with the reference.

Outcome per function: pass, wrong (different exit status or stdout), nocompile (the emitted C or
its link failed), decomp (unlace failed or did not export it), missing (not in the -O2 image),
setup (the program itself did not build or run). Only stdlib; the unlace binary is given with
--unlace (default: the same lookup as the score runner).

Limits: a function that refers to a by-address name (dat_..., sub_...) of the original image is
not resolved here, so it shows as nocompile. tools/semantic/run.py resolves those.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

from .. import paths
from . import corpus, runner

HEADER = re.compile(r"^// Function: (\S+) @ (0x[0-9a-fA-F]+)(.*)$")
MAIN_DECL = re.compile(r"^[A-Za-z_][^;{}#\n]*\bmain\s*\([^;{}]*\)\s*;[^\n]*\n", re.MULTILINE)
SHIM = paths.repo_root() / "tools" / "semantic"
OUTCOMES = ("pass", "wrong", "nocompile", "decomp", "missing", "setup")


def _run(cmd, cwd=None, timeout=120):
    try:
        p = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, errors="replace", timeout=timeout)
        return p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired:
        return None, "", "timeout after %ss" % timeout
    except FileNotFoundError as e:
        return 127, "", str(e)


def _first_error(text, limit=3):
    lines = [l for l in text.splitlines() if "error" in l.lower()] or text.strip().splitlines()
    return " | ".join(l.strip() for l in lines[:limit])[:400]


def _defined(obj, kinds=("T",)):
    """Global function symbols defined in one object: [name]."""
    rc, out, _ = _run(["nm", "--defined-only", str(obj)])
    names = []
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[1] in kinds:
            names.append(parts[2])
    return names


def _run_exe(exe, timeout):
    rc, out, _ = _run([str(exe)], cwd=exe.parent, timeout=timeout)
    return rc, out


def _program(doc, unit):
    for p in doc["program"]:
        if p["name"] == unit:
            return p
    raise SystemExit("no program %r in the manifest" % unit)


def _sources(doc, prog):
    base = Path(doc["_dir"])
    return [base / s for s in prog["sources"]], [base / i for i in prog.get("include", [])]


def relink_unit(doc, unit, compiler, opt, unlace, sleighpath, work, timeout=60, decomp_timeout=600):
    prog = _program(doc, unit)
    srcs, incs = _sources(doc, prog)
    cc = {"gcc": "gcc", "clang": "clang"}[compiler]
    if not shutil.which(cc):
        return [{"unit": unit, "compiler": compiler, "opt": opt, "function": "*", "outcome": "setup",
                 "detail": "%s not on PATH" % cc}]
    flags = ["-g", "-fno-pie", "-fno-stack-protector"] + doc["matrix"].get("cflags", []) + prog.get("cflags", [])
    inc = [a for i in incs for a in ("-I", str(i))]
    rows = []

    def row(fn, outcome, detail=""):
        rows.append({"unit": unit, "compiler": compiler, "opt": opt, "function": fn,
                     "outcome": outcome, "detail": detail})

    work.mkdir(parents=True, exist_ok=True)
    # 1. reference: -O0, weakened functions, linked and run
    ref_objs, names = [], set()
    for i, s in enumerate(srcs):
        obj = work / ("ref%d.o" % i)
        rc, _, err = _run([cc, "-c", "-O0"] + flags + inc + [str(s), "-o", str(obj)])
        if rc != 0:
            row("*", "setup", "reference compile %s: %s" % (s.name, _first_error(err)))
            return rows
        ref_objs.append(obj)
        names.update(n for n in _defined(obj) if n != "main")
    for obj in ref_objs:
        for n in sorted(set(_defined(obj)) & names):
            _run(["objcopy", "--weaken-symbol=" + n, str(obj)])
    ref = work / "ref"
    rc, _, err = _run([cc] + [str(o) for o in ref_objs] + ["-no-pie", "-lm", "-o", str(ref)])
    if rc != 0:
        row("*", "setup", "reference link: %s" % _first_error(err))
        return rows
    ref_res = _run_exe(ref, timeout)
    if ref_res[0] is None:
        row("*", "setup", "reference run: %s" % ref_res)
        return rows
    # 2. the optimised image, decompiled
    img_objs = []
    for i, s in enumerate(srcs):
        obj = work / ("img%d.o" % i)
        rc, _, err = _run([cc, "-c", "-" + opt] + flags + inc + [str(s), "-o", str(obj)])
        if rc != 0:
            row("*", "setup", "optimised compile %s: %s" % (s.name, _first_error(err)))
            return rows
        img_objs.append(obj)
    img = work / "img"
    rc, _, err = _run([cc] + [str(o) for o in img_objs] + ["-no-pie", "-lm", "-o", str(img)])
    if rc != 0:
        row("*", "setup", "optimised link: %s" % _first_error(err))
        return rows
    _run(["objcopy", "--strip-debug", str(img)])
    funcs = sorted(names)
    proj = work / "proj"
    shutil.rmtree(proj, ignore_errors=True)
    proj.mkdir(parents=True, exist_ok=True)
    header = proj / "img.h"
    rc, out, err = _run([unlace, "decomp_all", str(img), "--functions",
                         ",".join(funcs + ["main"]), "--sleighpath", sleighpath,
                         "--header", str(header)], timeout=decomp_timeout)
    c_file = proj / "img.c"
    if rc == 0:
        c_file.write_text(out)
    if rc != 0 or not out.strip() or not header.exists():
        for fn in funcs:
            row(fn, "decomp", "decomp_all: %s" % _first_error(out + err))
        return rows
    # main is decompiled only so the tested functions get their callers; its recovered
    # prototype is not one C allows for main, so it leaves the header.
    header.write_text(MAIN_DECL.sub("", header.read_text()))
    chunks = {}
    name, rest, buf = None, "", []
    for line in c_file.read_text(errors="replace").splitlines():
        m = HEADER.match(line)
        if m:
            if name:
                chunks[name] = ("\n".join(buf).strip(), rest)
            name, rest, buf = m.group(1), m.group(3), []
            continue
        if name:
            buf.append(line)
    if name:
        chunks[name] = ("\n".join(buf).strip(), rest)
    # 3. each function: compile its body alone, link over the weak reference, run, compare
    for fn in funcs:
        code, rest = chunks.get(fn, ("", ""))
        if not code and fn not in chunks:
            row(fn, "missing", "not in the -O2 image")
            continue
        if not code or "error" in rest:
            row(fn, "decomp", rest.strip() or "no body")
            continue
        tu = work / (fn + ".c")
        tu.write_text('#include "vector.h"\n#include "img.h"\n#include "shim.h"\n\n' + code + "\n")
        fobj, exe = work / (fn + ".o"), work / (fn + ".exe")
        rc, _, err = _run([cc, "-c", "-std=c11", "-O0", "-fwrapv", "-fno-strict-aliasing", "-w",
                           "-I", str(proj), "-I", str(SHIM)] + ["-fno-pie"] + [str(tu), "-o", str(fobj)])
        if rc != 0:
            row(fn, "nocompile", _first_error(err))
            continue
        rc, _, err = _run([cc] + [str(o) for o in ref_objs] + [str(fobj), "-no-pie", "-lm", "-o", str(exe)])
        if rc != 0:
            row(fn, "nocompile", "link: %s" % _first_error(err))
            continue
        got = _run_exe(exe, timeout)
        if got[0] == ref_res[0] and got[1] == ref_res[1]:
            row(fn, "pass")
        else:
            row(fn, "wrong", "exit %s want %s" % (got[0], ref_res[0]))
    return rows


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--manifest", type=Path, default=corpus.DEFAULT_MANIFEST)
    ap.add_argument("--unit", action="append", required=True)
    ap.add_argument("--compiler", action="append", default=None)
    ap.add_argument("--opt", action="append", default=None)
    ap.add_argument("--unlace", default=None)
    ap.add_argument("--sleighpath", default=str(paths.repo_root() / "specs"))
    ap.add_argument("--work", type=Path, default=Path(tempfile.gettempdir()) / "quality-relink")
    ap.add_argument("--json", type=Path, help="write every row here")
    args = ap.parse_args(argv)
    doc = corpus.load_manifest(args.manifest)
    unlace = runner.unlace_bin(args.unlace)
    rows = []
    for unit in args.unit:
        for comp in args.compiler or ["gcc"]:
            for opt in args.opt or ["O2"]:
                rows += relink_unit(doc, unit, comp, opt, unlace, args.sleighpath,
                                    args.work / unit / ("%s-%s" % (comp, opt)))
    counts = {k: sum(1 for r in rows if r["outcome"] == k) for k in OUTCOMES}
    print(json.dumps({"counts": counts, "rows": len(rows)}, indent=1))
    for r in rows:
        if r["outcome"] != "pass":
            print("%(unit)s %(compiler)s %(opt)s %(function)s: %(outcome)s: %(detail)s" % r)
    if args.json:
        args.json.write_text(json.dumps(rows, indent=1) + "\n")
    return 0 if all(r["outcome"] in ("pass", "missing") for r in rows) else 1


if __name__ == "__main__":
    sys.exit(main())
