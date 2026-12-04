# angr batch: decompile the functions at the given addresses with angr's decompiler.
#   <angr venv>/bin/python dump_angr.py <binary> <addrs.txt> <out.json> [--seconds N] [--scope]
# One CFG for the binary; the calling conventions of the listed functions and their
# callees; then each function with a time limit. The output maps each address to
# angr's pseudocode, or to "// decompile failed: <reason>". angr prints C, and Rust
# or Go for a binary it identifies as Rust or Go (its --rust / --go modes).
# The map is written after every function and an existing one is resumed: a function
# that brings the process down is recorded as failed before it starts.
# <out.json> minus ".json" plus ".meta.json" records angr's version, the flavor, the
# CFG's time and each function's time.
import argparse, json, logging, os, signal, sys, time

logging.disable(logging.CRITICAL)
import angr, networkx
from angr.analyses.decompiler.decompilation_options import PARAM_TO_OPTION
from angr.analyses.decompiler.structuring import DEFAULT_STRUCTURER
from angr.enums import Flavors

ap = argparse.ArgumentParser()
ap.add_argument("binary")
ap.add_argument("addrs")
ap.add_argument("out")
ap.add_argument("--seconds", type=float, default=120)
ap.add_argument("--scope", action="store_true", help="recover the CFG from the listed functions only, not the whole binary")
args = ap.parse_args()


class TimeLimit(BaseException):
    """BaseException: angr's broad `except Exception` handlers must not swallow it."""


def on_alarm(signum, frame):
    raise TimeLimit()


signal.signal(signal.SIGALRM, on_alarm)
meta_path = args.out[: -len(".json")] + ".meta.json" if args.out.endswith(".json") else args.out + ".meta.json"
out = json.load(open(args.out)) if os.path.exists(args.out) else {}
meta = json.load(open(meta_path)) if os.path.exists(meta_path) else {"times": {}}


def save():
    for path, obj in ((args.out, out), (meta_path, meta)):
        with open(path + ".tmp", "w") as f:
            json.dump(obj, f)
        os.replace(path + ".tmp", path)


wanted = [l.strip() for l in open(args.addrs) if l.strip()]
todo = [a for a in wanted if a not in out]
if not todo:
    sys.exit(0)

t0 = time.monotonic()
proj = angr.Project(args.binary, auto_load_libs=False)
obj = proj.loader.main_object
rebase = obj.mapped_base - obj.linked_base
starts = [int(a, 16) + rebase for a in todo]
if args.scope:
    regions = [(s.vaddr, s.vaddr + s.memsize) for s in obj.sections if s.is_executable and s.memsize > 0]
    cfg = proj.analyses.CFGFast(normalize=True, data_references=True, regions=regions, start_at_entry=False, function_starts=starts, force_smart_scan=False)
else:
    cfg = proj.analyses.CFGFast(normalize=True, data_references=True, function_starts=starts)
flavor = Flavors.RUST_FLAVOR if proj.is_rust_binary else Flavors.GO_FLAVOR if proj.is_go_binary else None
callgraph = proj.kb.functions.callgraph
reachable = set(s for s in starts if s in callgraph)
for s in list(reachable):
    reachable |= networkx.descendants(callgraph, s)
proj.analyses.CompleteCallingConventions(cfg=cfg.model, analyze_callsites=True, prioritize_func_addrs=sorted(reachable), skip_other_funcs=True)
if flavor == Flavors.RUST_FLAVOR:
    proj.analyses.RustSymbolRecovery()
    proj.analyses.TypeDBLoader()
meta.update(version=angr.__version__, flavor=flavor or "c", cfg_seconds=round(time.monotonic() - t0, 2), functions=len(cfg.functions), scope=args.scope)
options = [(PARAM_TO_OPTION["structurer_cls"], DEFAULT_STRUCTURER.NAME), (PARAM_TO_OPTION["show_casts"], True)]

for a, start in zip(todo, starts):
    out[a] = "// decompile failed: the process died while decompiling this function"
    save()
    t = time.monotonic()
    try:
        f = cfg.functions.function(addr=start)
        if f is None:
            text = "// decompile failed: no function at this address in angr's CFG"
        else:
            signal.setitimer(signal.ITIMER_REAL, args.seconds)
            try:
                dec = proj.analyses.Decompiler(f, cfg=cfg, options=options, fail_fast=True, **({"flavor": flavor} if flavor else {}))
            finally:
                signal.setitimer(signal.ITIMER_REAL, 0)
            text = dec.codegen.text if dec.codegen and dec.codegen.text else "// decompile failed: no code output"
    except TimeLimit:
        text = f"// decompile failed: time limit of {args.seconds:g} s"
    except KeyboardInterrupt:
        # Interrupted, not failed: the next run decompiles the function again.
        del out[a]
        save()
        raise
    except Exception as e:
        text = f"// decompile failed: {type(e).__name__}: {str(e).splitlines()[0] if str(e) else ''}".rstrip(": ")
    out[a] = text
    meta["times"][a] = round(time.monotonic() - t, 2)
save()
