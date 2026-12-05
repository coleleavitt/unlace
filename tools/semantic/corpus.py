"""Real-program corpus mode of the semantic suite (tools/semantic/run.py --corpus).

The programs under tests/corpus (corpus.toml) are small deterministic C programs, the vendored
crypto-algorithms among them. For every program and configuration the driver

  1. builds the program from its own sources at -O2, links it, and keeps a stripped twin of that build
     (the reference: its exit status and stdout are what every swapped build must reproduce);
  2. decompiles the stripped twin with "unlace decompile-project"; the functions come out as
     sub_<addr>, and the unstripped twin names them;
  3. for each function the program's own sources define, builds the same sources at -O0 with
     -ffunction-sections (so nothing inlines the function), weakens that function's symbol, compiles
     the decompiled body with the project header and shim.h, renames its sub_<addr> references to the
     symbols they stand for, links the decompiled object as the strong definition, runs the result and
     compares exit status and stdout with the reference;
  4. measures the printed C of each function (scripts/quality/textmetrics.py, srcmetrics.py).

A function that is, or calls, a compiler clone (f.part.0, f.constprop.0, f.cold) cannot be swapped
alone and is reported as untestable. Outcomes: pass, wrong, nocompile, decomp, untestable, setup.
Ported from the archived master's xtask/src/corpus/recompile.rs (issue #1294).
"""
import concurrent.futures
import json
import platform
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

import run as sem

REPO = sem.REPO
sys.path.insert(0, str(REPO))
from scripts.quality import srcmetrics, textmetrics  # noqa: E402

OPT = "O2"
ADDR_HEADER = re.compile(r"^// Function: (\S+) @ (0x[0-9a-fA-F]+)(.*)$")
SUB_REF = re.compile(r"\bsub_([0-9a-fA-F]+)\b")
CORPUS_OUTCOMES = ("pass", "wrong", "nocompile", "decomp", "untestable", "setup")
MAIN_FLAGS = ["-std=gnu11"]


def load_programs(corpus_dir, names=()):
    with open(Path(corpus_dir) / "corpus.toml", "rb") as f:
        programs = tomllib.load(f)["program"]
    if names:
        want = set(names)
        programs = [p for p in programs if p["name"] in want]
    return programs


def split_by_address(c_text):
    """{address: (name, code)} for every function of a decompile-project .c file."""
    out, cur, buf = {}, None, []
    for line in c_text.splitlines():
        m = ADDR_HEADER.match(line)
        if m:
            if cur:
                out[cur[1]] = (cur[0], "\n".join(buf).strip())
            cur, buf = (m.group(1), int(m.group(2), 16)), []
        elif cur:
            buf.append(line)
    if cur:
        out[cur[1]] = (cur[0], "\n".join(buf).strip())
    return out


def behaviour(cfg, exe, timeout):
    """(exit status, stdout) with no ASLR and an empty environment, so a decompiled function that
    reads uninitialised stack behaves the same on every run; None status is a timeout."""
    prefix = ["setarch", platform.machine(), "-R"] if not cfg["run"] and shutil.which("setarch") else []
    try:
        p = subprocess.run(prefix + cfg["run"] + ["./" + exe.name], cwd=exe.parent, capture_output=True,
                           env={}, timeout=timeout, preexec_fn=sem.no_core_dumps)
        return p.returncode, p.stdout.decode(errors="replace")
    except subprocess.TimeoutExpired:
        return None, ""


def compile_flags(cfg, prog, corpus_dir):
    return (cfg["flags"] + MAIN_FLAGS + ["-I", str(Path(corpus_dir) / "include")] + list(prog.get("cflags", [])))


def run_program(args, cfg_name, prog):
    """Rows and metric records for one program under one configuration."""
    cfg = sem.CONFIGS[cfg_name]
    corpus_dir = Path(args.corpus).resolve()
    work = Path(args.work).resolve() / "corpus" / cfg_name / prog["name"]
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    nm, objcopy = sem.tool("llvm-nm"), sem.tool("llvm-objcopy")
    cc = cfg["cc"]
    case = "corpus/" + prog["name"]
    rows, metrics = [], []

    def row(fn, outcome, detail=""):
        rows.append({"config": cfg_name, "opt": OPT, "case": case, "function": fn, "outcome": outcome, "detail": detail})

    flags = compile_flags(cfg, prog, corpus_dir)
    sources = [corpus_dir / s for s in prog["sources"]]

    def build(tag, level, extra):
        objs = []
        for i, src in enumerate(sources):
            obj = work / ("%s%d.o" % (tag, i))
            rc, out, err = sem.sh(cc + ["-c", "-" + level, "-ffunction-sections", "-I", str(src.parent)] + flags + extra
                                  + [str(src), "-o", str(obj)])
            if rc != 0:
                return None, "%s compile of %s: %s" % (tag, src.name, sem.first_error(err))
            objs.append(obj)
        return objs, ""

    opt_objs, why = build("opt", OPT, [])
    if opt_objs is None:
        row("*", "setup", why)
        return rows, metrics
    ref = work / "ref_symbols"
    rc, out, err = sem.sh(cc + [str(o) for o in opt_objs] + ["-o", str(ref)] + cfg["link"] + ["-lm"])
    if rc != 0:
        row("*", "setup", "link: " + sem.first_error(err))
        return rows, metrics
    stripped = work / "prog"
    rc, out, err = sem.sh([objcopy, "--strip-all", str(ref), str(stripped)])
    if rc != 0:
        row("*", "setup", "strip: " + sem.first_error(err))
        return rows, metrics
    expected = behaviour(cfg, ref, args.timeout)
    if expected[0] is None:
        row("*", "setup", "the reference program timed out")
        return rows, metrics
    (work / "reference.txt").write_text("exit %s\n%s" % expected)

    helpers, why = build("helper", "O0", [])
    if helpers is None:
        row("*", "setup", why)
        return rows, metrics

    own = {}
    for obj in opt_objs:
        for kind, name in sem.symbols(nm, obj):
            if kind == "T" and name != "main":
                own[name] = None
    image = sem.Elf(ref)
    for value, size, name in image.symbols:
        if name in own:
            own[name] = value
    functions = {n: a for n, a in own.items() if a is not None}
    clone_addrs = {value for value, size, name in image.symbols if "." in name and not name.startswith(".")}
    by_addr = {a: n for n, a in functions.items()}
    local_data, shared = {}, {}
    for obj in helpers:
        for kind, name in sem.symbols(nm, obj):
            if kind in ("b", "d", "r", "s") and sem.IDENT.match(name):
                local_data.setdefault(obj, []).append(name)
                shared[name] = shared.get(name, 0) + 1
    linkable = set(functions) | {n for o in helpers for t, n in sem.symbols(nm, o) if t in ("T", "D", "B", "R", "W", "V")}
    linkable |= {n for names in local_data.values() for n in names if shared[n] == 1}

    proj = work / "proj"
    cmd = args.wrap + [args.unlace, "decompile-project", str(stripped), "-o", str(proj), "--sleighpath", args.sleighpath,
                       "--option", "protoorder", "cycles", "--option", "symbolnamechars", "ident"]
    for name, value in args.option:
        cmd += ["--option", name, value]
    rc, out, err = sem.sh(cmd, timeout=args.decomp_timeout)
    (work / "decompile.log").write_text(out + err)
    found = sorted(proj.glob("*.c")) if proj.exists() else []
    c_file = found[0] if found else proj / "prog.c"
    if rc != 0 or not c_file.exists():
        for fn in sorted(functions):
            row(fn, "decomp", "decompile-project: " + sem.first_error(out + err))
        return rows, metrics
    header = next(iter(sorted(proj.glob("*.h"))), None)
    if header is not None:
        header.write_text(sem.MAIN_DECL.sub("", header.read_text()))
    chunks = split_by_address(c_file.read_text())
    renames = {}
    for addr, (name, code) in chunks.items():
        real = by_addr.get(addr)
        if real is not None and real != name:
            renames[name] = real

    printed_metrics = {}
    src_info = {}
    for src in sources:
        src_info.update(srcmetrics.source_functions(src.read_text()))
    for fn in sorted(functions):
        addr = functions[fn]
        name, code = chunks.get(addr, (None, ""))
        if not code:
            row(fn, "decomp", "not in the export")
            continue
        m = textmetrics.measure(srcmetrics.function_text(code))
        m["gotos"] = srcmetrics.count_gotos(code)
        m["lines"] = srcmetrics.printed_lines(code)
        info = src_info.get(fn)
        if info is not None:
            m["src_lines"] = info["lines"]
            m["arity_mismatch"] = int(srcmetrics.printed_arity(code) != info["arity"])
        metrics.append({"config": cfg_name, "case": case, "function": fn, **m})

        clones = sorted({int(a, 16) for a in SUB_REF.findall(code)} & clone_addrs)
        if clones:
            row(fn, "untestable", "calls a compiler clone at 0x%x" % clones[0])
            continue
        d = work / fn
        d.mkdir()
        src = d / "decompiled.c"
        src.write_text('#include "vector.h"\n#include "%s"\n#include "shim.h"\n\n' % header.name + code + "\n")
        fobj = d / "decompiled.o"
        rc, out, err = sem.sh(cc + ["-c", "-std=c11", "-O0", "-fwrapv", "-fno-strict-aliasing", "-w",
                                    "-I", str(proj), "-I", str(sem.HERE)] + cfg["flags"] + [str(src), "-o", str(fobj)])
        if rc != 0:
            row(fn, "nocompile", sem.first_error(err.replace(str(d) + "/", "")))
            continue
        rc, out, err = sem.sh([objcopy] + ["--redefine-sym=%s=%s" % kv for kv in sorted(renames.items())] + [str(fobj)])
        if rc != 0:
            row(fn, "nocompile", "objcopy: " + sem.first_error(err))
            continue
        rc, out, err = sem.sh([nm, "--undefined-only", str(fobj)])
        wanted = {l.split()[-1] for l in out.splitlines() if l.strip()}
        extra = []
        asm, unresolved = sem.resolve_by_address(image, wanted, linkable)
        if asm.strip():
            (d / "data.s").write_text(asm)
            extra = [str(d / "data.s")]
        objs = []
        for i, helper in enumerate(helpers):
            out_obj = d / ("helper%d.o" % i)
            globalize = ["--globalize-symbol=" + n for n in local_data.get(helper, []) if shared[n] == 1]
            rc, out, err = sem.sh([objcopy, "--weaken-symbol=" + fn] + globalize + [str(helper), str(out_obj)])
            if rc != 0:
                break
            objs.append(str(out_obj))
        if rc != 0:
            row(fn, "nocompile", "objcopy: " + sem.first_error(err))
            continue
        exe = d / "program"
        rc, out, err = sem.sh(cc + [str(fobj)] + objs + extra + ["-o", str(exe)] + cfg["link"] + ["-lm"])
        if rc != 0:
            row(fn, "nocompile", "link: " + sem.first_error(err))
            continue
        got = behaviour(cfg, exe, args.timeout)
        (d / "out.txt").write_text("exit %s\n%s" % got)
        row(fn, "pass") if got == expected else row(fn, "wrong", sem.describe_diff(expected, got))
    return rows, metrics


def markdown(rows):
    configs = sorted({r["config"] for r in rows})
    index = {(r["case"], r["function"], r["config"]): r["outcome"] for r in rows}
    out = ["| program | function | " + " | ".join(configs) + " |", "|---|---|" + "---|" * len(configs)]
    for case, fn in sorted({(r["case"], r["function"]) for r in rows}):
        out.append("| %s | %s | %s |" % (case, fn, " | ".join(index.get((case, fn, c), "") for c in configs)))
    out += ["", "| config | " + " | ".join(CORPUS_OUTCOMES) + " |", "|---|" + "---|" * len(CORPUS_OUTCOMES)]
    for c in configs:
        n = [sum(1 for r in rows if r["config"] == c and r["outcome"] == k) for k in CORPUS_OUTCOMES]
        out.append("| %s | %s |" % (c, " | ".join(map(str, n))))
    return "\n".join(out) + "\n"


def main(args):
    programs = load_programs(args.corpus, [p for p in args.programs.split(",") if p])
    if not programs:
        raise SystemExit("no program of %s/corpus.toml matches --programs" % args.corpus)
    configs = args.config.split(",")
    for cfg in configs:
        if cfg not in sem.CONFIGS:
            raise SystemExit("unknown config " + cfg)
        if sem.CONFIGS[cfg]["run"] and not shutil.which(sem.CONFIGS[cfg]["run"][0]):
            raise SystemExit("%s needs %s on PATH" % (cfg, sem.CONFIGS[cfg]["run"][0]))
        if not sem.CONFIGS[cfg]["run"] and not cfg.startswith("x86_64"):
            raise SystemExit("%s: the corpus mode runs the x86_64 configurations" % cfg)
    jobs = [(cfg, prog) for cfg in configs for prog in programs]
    rows, metrics = [], []
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        for r, m in pool.map(lambda j: run_program(args, *j), jobs):
            rows.extend(r)
            metrics.extend(m)
    rows.sort(key=lambda r: (r["case"], r["function"], r["config"]))
    metrics.sort(key=lambda m: (m["case"], m["function"], m["config"]))
    table = markdown(rows)
    print(table)
    if args.details:
        for r in rows:
            if r["outcome"] != "pass":
                print("%(config)s %(case)s.%(function)s: %(outcome)s: %(detail)s" % r)
    if args.json:
        Path(args.json).write_text(json.dumps(rows, indent=1) + "\n")
    if args.markdown:
        Path(args.markdown).write_text(table)
    if args.metrics_json:
        Path(args.metrics_json).write_text(json.dumps(metrics, indent=1) + "\n")
    outcomes = {"%(config)s %(opt)s %(case)s.%(function)s" % r: r["outcome"] for r in rows}
    if args.save_baseline:
        sem.write_outcomes(args.save_baseline, sem.merge_outcomes(args.save_baseline, outcomes))
    if any(r["outcome"] == "setup" for r in rows):
        return 2
    if args.baseline:
        return sem.compare_baseline(args.baseline, outcomes)
    return 0 if all(r["outcome"] in ("pass", "untestable") for r in rows) else 1
