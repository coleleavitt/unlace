#!/usr/bin/env python3
"""Check crates/unlace-decomp/phases.toml [[settable]] rows against what
crates/unlace-middle/build.rs accepts, without compiling. Exit 1 on any problem."""
import sys
import tomllib

REQ_STR = ["option", "values", "default", "phase", "subphase", "strength", "rewind",
           "issue", "summary", "use_when", "example", "source_decompiler",
           "inspiration", "change_kind", "tier", "symptoms"]
PHASES = {"infra"} | {f"P{i}" for i in range(10)}
STRENGTHS = {"NONE", "HINT", "HARD"}
TIERS = {"core", "transform", "analysis"}

path = sys.argv[1] if len(sys.argv) > 1 else "crates/unlace-decomp/phases.toml"
try:
    doc = tomllib.load(open(path, "rb"))
except tomllib.TOMLDecodeError as e:
    print(f"{path}: TOML parse error: {e}")
    sys.exit(1)
bad = []
seen = set()
for r in doc.get("settable", []):
    name = r.get("option", "?")
    if name in seen:
        bad.append(f"{name}: duplicate option")
    seen.add(name)
    for k in REQ_STR:
        if k not in r:
            bad.append(f"{name}: missing {k}")
        elif not isinstance(r[k], str):
            bad.append(f"{name}: {k} must be a string, got {type(r[k]).__name__}")
    if not isinstance(r.get("destructive"), bool):
        bad.append(f"{name}: destructive must be true/false")
    if r.get("phase") not in PHASES:
        bad.append(f"{name}: bad phase {r.get('phase')!r}")
    if r.get("rewind") not in PHASES:
        bad.append(f"{name}: bad rewind {r.get('rewind')!r}")
    if r.get("strength") not in STRENGTHS:
        bad.append(f"{name}: bad strength {r.get('strength')!r}")
    if r.get("tier") not in TIERS:
        bad.append(f"{name}: bad tier {r.get('tier')!r}")
    live = [r.get(k) for k in ("live_field", "live_true", "live_false")]
    if any(v is not None for v in live) and not all(v is not None for v in live):
        bad.append(f"{name}: live_field/live_true/live_false must be all set or all absent")
for b in bad:
    print(b)
sys.exit(1 if bad else 0)
