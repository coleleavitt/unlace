#!/usr/bin/env python3
"""Golden triage ledger gate: every golden artifact has one classified row with a reason and next action.

Reads tests/golden/triage.toml (see its header for the classes) and checks, without running anything:
  - every file under tests/golden/vectors (csv, and lift/*.txt except README.md) has exactly one [[golden]] row;
  - every [[golden]] row names an existing file, a valid class, a reason and a next action, and an existing
    replay test (`consumer`) that reads that file (its text names the file or the lift directory); an
    exact-pass row's consumer must contain a #[test] function (a stub file cannot replay the golden);
  - every snapshot-manifest.json test whose status is not "ok" has one [[manifest]] row with a valid class,
    reason and next action; a [[manifest]] row for a test that is "ok" (or absent) is stale and fails;
  - docs/baseline.json is only ever re-pinned with a reason. A [[baseline]] row names one baseline key
    ("data:<assertion name>") that is not in the passing list: stale-golden or mixed when the assertion was
    retired (deleted, renamed, moved to a stage test), producer-bug when the assertion is right and fails.
    The producer-bug rows must number data_footer's applied minus succeeded. With --base REF (a git ref
    of the target branch) every key REF's baseline pins and this one does not needs such a row.
  - with --parity-ledger target/parity-ledger.toml (written by a full parity run): a failing datatest
    assertion needs a producer-bug row, a producer-bug row needs a failing assertion, and a retired key must
    no longer be an assertion of the corpus.
Whether a row still matches is decided by its consumer test, not here.
"""
from pathlib import Path
import argparse
import json
import subprocess
import sys

try:
    import tomllib
except ModuleNotFoundError:
    tomllib = None

CLASSES = {"exact-pass", "mixed", "stale-golden", "producer-bug"}
LEDGER = "tests/golden/triage.toml"
VECTORS = "tests/golden/vectors"
MANIFEST = "tests/golden/snapshot-manifest.json"
BASELINE = "docs/baseline.json"
RETIRED = {"stale-golden", "mixed"}


def _needs_text(row: dict, where: str) -> list[str]:
    errors = []
    if row.get("class") not in CLASSES:
        errors.append(f"{where}: class {row.get('class')!r} is not one of {sorted(CLASSES)}")
    for key in ("reason", "next_action"):
        if not str(row.get(key, "")).strip():
            errors.append(f"{where}: missing {key}")
    return errors


def _baseline_rows(ledger: dict, passing: set[str]) -> tuple[dict[str, dict], list[str]]:
    rows: dict[str, dict] = {}
    errors: list[str] = []
    for row in ledger.get("baseline", []):
        key = row.get("key", "")
        where = f"{LEDGER} [baseline {key}]"
        if key in rows:
            errors.append(f"{where}: more than one row")
            continue
        rows[key] = row
        if row.get("class") == "exact-pass":
            errors.append(f"{where}: exact-pass is the passing list itself; a row is for a key that left it")
        else:
            errors += _needs_text(row, where)
        if key in passing:
            errors.append(f"{where}: the key is in {BASELINE} passing, so it is not retired or failing")
    return rows, errors


def baseline_errors(root: Path, ledger: dict, base_passing: set[str] | None = None) -> list[str]:
    """The [[baseline]] rows against docs/baseline.json (and the target branch's, when given)."""
    doc = json.loads((root / BASELINE).read_text())
    passing = set(doc.get("passing", []))
    rows, errors = _baseline_rows(ledger, passing)
    failing = sum(1 for r in rows.values() if r.get("class") == "producer-bug")
    footer = doc.get("data_footer")
    if isinstance(footer, list) and len(footer) == 2 and footer[0] - footer[1] != failing:
        errors.append(
            f"{BASELINE}: data_footer {footer} means {footer[0] - footer[1]} failing assertions, "
            f"but {LEDGER} has {failing} producer-bug [[baseline]] rows"
        )
    if base_passing is not None:
        for key in sorted(base_passing - passing - rows.keys()):
            errors.append(
                f"{BASELINE}: key {key!r} left the passing list with no [[baseline]] row; "
                f"re-pinning needs a class, a reason and a next action in {LEDGER}"
            )
    return errors


def parity_errors(ledger: dict, parity: dict) -> list[str]:
    """The [[baseline]] rows against a full parity run's target/parity-ledger.toml."""
    rows = {r.get("key", ""): r for r in ledger.get("baseline", [])}
    data = [a for a in parity.get("assertion", []) if str(a.get("corpus", "")).endswith("datatests")]
    produced = {a["key"] for a in data}
    failing = {a["key"] for a in data if a.get("status") == "fail"}
    failing |= {a["key"] for a in parity.get("absent", [])}
    errors = []
    for key in sorted(failing):
        if rows.get(key, {}).get("class") != "producer-bug":
            errors.append(f"{key!r} fails the parity run and has no producer-bug [[baseline]] row in {LEDGER}")
    for key, row in sorted(rows.items()):
        where = f"{LEDGER} [baseline {key}]"
        if row.get("class") == "producer-bug" and key not in failing:
            errors.append(f"{where}: stale, the assertion no longer fails")
        if row.get("class") in RETIRED and key in produced:
            errors.append(f"{where}: retired, but the corpus still has an assertion with this key")
    return errors


def check(root: Path, base_passing: set[str] | None = None, parity: dict | None = None) -> list[str]:
    if tomllib is None:
        return ["tomllib needed (Python 3.11+)"]
    ledger_path = root / LEDGER
    if not ledger_path.is_file():
        return [f"{LEDGER}: missing"]
    ledger = tomllib.loads(ledger_path.read_text())
    errors: list[str] = []

    vectors = root / VECTORS
    on_disk = {p.relative_to(root).as_posix() for p in vectors.glob("*.csv")}
    on_disk |= {p.relative_to(root).as_posix() for p in (vectors / "lift").glob("*.txt") if p.name != "README.md"}
    rows: dict[str, dict] = {}
    for row in ledger.get("golden", []):
        path = row.get("path", "")
        if path in rows:
            errors.append(f"{path}: more than one [[golden]] row")
            continue
        rows[path] = row
        where = f"{LEDGER} [{path}]"
        errors += _needs_text(row, where)
        if not (root / path).is_file():
            errors.append(f"{where}: file does not exist")
        consumer = row.get("consumer", "")
        consumer_path = root / consumer
        if not consumer or not consumer_path.is_file():
            errors.append(f"{where}: consumer {consumer!r} does not exist")
        else:
            consumer_text = consumer_path.read_text()
            marker = "vectors/lift" if "/lift/" in path else Path(path).name
            if marker not in consumer_text:
                errors.append(f"{where}: consumer {consumer} does not read {marker}")
            if row.get("class") == "exact-pass" and "#[test]" not in consumer_text:
                errors.append(f"{where}: exact-pass consumer {consumer} has no #[test] function to replay the file")
    for path in sorted(on_disk - rows.keys()):
        errors.append(f"{path}: no [[golden]] row in {LEDGER}")

    manifest = json.loads((root / MANIFEST).read_text())["tests"]
    non_ok = {name for name, test in manifest.items() if test.get("status") != "ok"}
    manifest_rows: dict[str, dict] = {}
    for row in ledger.get("manifest", []):
        name = row.get("name", "")
        if name in manifest_rows:
            errors.append(f"{LEDGER} [manifest {name}]: more than one row")
            continue
        manifest_rows[name] = row
        where = f"{LEDGER} [manifest {name}]"
        errors += _needs_text(row, where)
        if name not in non_ok:
            errors.append(f"{where}: stale, test is absent or has status ok")
    for name in sorted(non_ok - manifest_rows.keys()):
        errors.append(f"{MANIFEST}: test {name!r} is not ok and has no [[manifest]] row in {LEDGER}")
    errors += baseline_errors(root, ledger, base_passing)
    if parity is not None:
        errors += parity_errors(ledger, parity)
    return errors


def _base_passing(root: Path, ref: str) -> set[str]:
    text = subprocess.run(["git", "show", f"{ref}:{BASELINE}"], cwd=root, capture_output=True, text=True, check=True).stdout
    return set(json.loads(text).get("passing", []))


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--base", metavar="REF", help="git ref of the target branch: keys it pins must stay pinned or have a row")
    ap.add_argument("--parity-ledger", metavar="TOML", help="target/parity-ledger.toml of a full parity run")
    args = ap.parse_args()
    root = Path(__file__).resolve().parents[1]
    parity = tomllib.loads(Path(args.parity_ledger).read_text()) if args.parity_ledger else None
    errors = check(root, _base_passing(root, args.base) if args.base else None, parity)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        raise SystemExit(1)
    print("Golden triage ledger: every golden artifact has a classified row")
