#!/usr/bin/env python3
"""Check crates/unlace-decomp/phases.toml [[settable]] rows against what
crates/unlace-middle/build.rs accepts, without compiling. Exit 1 on any problem."""
import re
import sys
import tomllib

TABLES = ["group", "subphase", "surface", "settable"]
REQ_STR = ["option", "values", "default", "phase", "subphase", "strength", "rewind",
           "issue", "summary", "use_when", "example", "source_decompiler",
           "inspiration", "change_kind", "tier", "symptoms"]
LIVE = ["live_field", "live_true", "live_false"]
FIELDS = set(REQ_STR) | {"destructive"} | set(LIVE)
PHASES = {"infra"} | {f"P{i}" for i in range(10)}
STRENGTHS = {"NONE", "HINT", "HARD"}
TIERS = {"core", "transform", "analysis"}


def ident(name: str) -> str:
    """build.rs `ident`: the Rust field an option name becomes."""
    return re.sub(r"[^0-9A-Za-z]", "_", name)


def problems(doc: dict) -> list[str]:
    bad = []
    for table in TABLES:
        if not isinstance(doc.get(table), list):
            bad.append(f"missing [[{table}]] table")
    bad += [f"unknown table {t!r}" for t in doc if t not in TABLES]
    fields: dict[str, str] = {}
    for r in doc.get("settable", []) if isinstance(doc.get("settable"), list) else []:
        name = r.get("option", "?")
        field = ident(name) if isinstance(name, str) else name
        if field in fields:
            bad.append(f"{name}: duplicate option" if fields[field] == name
                       else f"{name}: same Rust field as {fields[field]}")
        fields.setdefault(field, name)
        bad += [f"{name}: unknown field {k}" for k in r if k not in FIELDS]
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
        live = [r.get(k) for k in LIVE]
        if any(v is not None for v in live) and not all(v is not None for v in live):
            bad.append(f"{name}: live_field/live_true/live_false must be all set or all absent")
        bad += [f"{name}: {k} must be a string, got {type(r[k]).__name__}"
                for k in LIVE if k in r and not isinstance(r[k], str)]
    return bad


def main() -> int:
    path = sys.argv[1] if len(sys.argv) > 1 else "crates/unlace-decomp/phases.toml"
    try:
        doc = tomllib.load(open(path, "rb"))
    except tomllib.TOMLDecodeError as e:
        print(f"{path}: TOML parse error: {e}")
        return 1
    bad = problems(doc)
    for b in bad:
        print(b)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
