"""Hex-Rays decompiles, scoring, the merge gate and the IDA comparison."""
from __future__ import annotations

import hashlib
import json
import os
import shutil
import subprocess
import sys
import time
import tomllib
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from scripts.quality import db, report, runner

IDA_SCRIPT = Path(__file__).with_name("ida_decompile.py")

# Metrics read from fields only unlace's JSON carries (variables, warnings, line maps) or
# from unlace's own spellings; IDA's value says nothing about IDA, so the report marks
# them not comparable and the views leave them out.
UNLACE_ONLY = ("local_type_f1", "local_count_err", "warnings", "addr_coverage", "undefined_vars",
               "unstructured_gotos", "txt_leaked_temps", "leaked_temp_decls")

# Binary-level totals live on a `<binary>` pseudo-function; they are not per-function scores.
BINARY_KEY = "<binary>"

VIEWS = f"""
CREATE VIEW IF NOT EXISTS latest_runs AS
  SELECT tool, max(id) AS run_id FROM runs WHERE finished IS NOT NULL GROUP BY tool;
CREATE VIEW IF NOT EXISTS vs_ida AS
  SELECT b.corpus_id AS binary, b.compiler, b.opt, b.arch, f.name AS function, r.metric,
         r.value AS unlace, i.value AS ida, m.higher_is_better
  FROM results r
  JOIN results i ON i.function_id = r.function_id AND i.metric = r.metric
       AND i.run_id = (SELECT run_id FROM latest_runs WHERE tool = 'ida')
  JOIN functions f ON f.id = r.function_id JOIN binaries b ON b.id = f.binary_id
  LEFT JOIN metrics m ON m.name = r.metric
  WHERE r.run_id = (SELECT run_id FROM latest_runs WHERE tool = 'unlace')
    AND f.key <> '{BINARY_KEY}'
    AND r.metric NOT IN ({", ".join(f"'{m}'" for m in UNLACE_ONLY)});
CREATE VIEW IF NOT EXISTS unlace_worse_than_ida AS
  SELECT * FROM vs_ida
  WHERE (higher_is_better = 1 AND unlace < ida) OR (higher_is_better = 0 AND unlace > ida);
"""


def connect(path: Path):
    con = db.connect(path)
    for view in ("unlace_worse_than_ida", "vs_ida", "latest_runs"):
        con.execute(f"DROP VIEW IF EXISTS {view}")
    con.executescript(VIEWS)
    return con


def finished_run(con, ref) -> int:
    """A run id, or the newest FINISHED run with that label (an interrupted or running
    scoring run is never compared)."""
    if isinstance(ref, int) or str(ref).isdigit():
        row = con.execute("SELECT id FROM runs WHERE id=? AND finished IS NOT NULL", (int(ref),)).fetchone()
    else:
        row = con.execute("SELECT id FROM runs WHERE label=? AND finished IS NOT NULL ORDER BY id DESC LIMIT 1",
                          (ref,)).fetchone()
    if not row:
        raise SystemExit(f"no finished run {ref!r} in the database")
    return row[0]


def _sha256(path: Path) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def _workdir(out: Path, b: dict) -> Path:
    return out / b["id"].replace("/", "__")


def ida_python() -> str:
    return os.environ.get("ORACLE_IDA_PYTHON", sys.executable)


def decompile_with_ida(bins: list[dict], out: Path, jobs: int, timeout: int,
                       unlace: str | None) -> dict:
    """Hex-Rays every binary into `out/<id>/ida.json` (+ the .i64 and its idb export).
    A previous `ida.json` is reused only when it was made from the same bytes."""
    out.mkdir(parents=True, exist_ok=True)

    def work(b: dict) -> tuple[str, str | None]:
        wd = _workdir(out, b)
        doc = wd / "ida.json"
        sha = _sha256(Path(b["stripped"]))
        if doc.is_file():
            try:
                if json.loads(doc.read_text()).get("sha256") == sha:
                    return b["id"], None
            except (OSError, json.JSONDecodeError):
                pass
            shutil.rmtree(wd)
        wd.mkdir(parents=True, exist_ok=True)
        copy = wd / Path(b["stripped"]).name
        shutil.copyfile(b["stripped"], copy)
        tmp = wd / "ida.json.tmp"
        try:
            p = subprocess.run([ida_python(), str(IDA_SCRIPT), str(copy), str(tmp)],
                               capture_output=True, text=True, timeout=timeout, cwd=wd)
        except subprocess.TimeoutExpired:
            return b["id"], f"timeout after {timeout}s"
        if p.returncode != 0 or not tmp.is_file():
            return b["id"], f"exit {p.returncode}: {p.stderr.strip()[-300:]}"
        data = json.loads(tmp.read_text())
        data["sha256"] = sha
        doc.write_text(json.dumps(data))
        tmp.unlink()
        i64 = copy.with_name(copy.name + ".i64")
        if unlace and i64.is_file():
            e = subprocess.run([unlace, "idb", "export-sqlite", str(i64), str(wd / "ida.sqlite"),
                                "--force"], capture_output=True, text=True, timeout=timeout)
            if e.returncode != 0 or not (wd / "ida.sqlite").is_file():
                return b["id"], f"idb export-sqlite exit {e.returncode}: {e.stderr.strip()[-300:]}"
        return b["id"], None

    with ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        results = list(pool.map(work, bins))
    failed = {i: e for i, e in results if e}
    return {"binaries": len(bins), "failed": failed}


def ingest_ida(con, bins: list[dict], out: Path, label: str) -> int:
    """Score every `ida.json` under `out` as one run with tool 'ida'. A binary IDA failed
    on is recorded as failed and scores nothing, so it never reads as Hex-Rays missing
    its functions."""
    run_id = db.new_run(con, label=label, tool="ida", started=time.strftime("%Y-%m-%dT%H:%M:%S"),
                        options=[], extra_args=[], note=f"Hex-Rays via idalib, {out}")
    for b in bins:
        gt = json.loads(Path(b["gt"]).read_text())
        doc_path = _workdir(out, b) / "ida.json"
        doc = json.loads(doc_path.read_text()) if doc_path.is_file() else None
        if doc is not None and doc.get("sha256") not in (None, _sha256(Path(b["stripped"]))):
            doc = None
        if doc is not None:
            cards, stats = runner.score_binary(gt, doc)
            runner._store(con, run_id, b, gt, cards, doc, keep_code=False)
            status, err = "ok", None
        else:
            stats, status, err = {}, "failed", "no ida.json for these bytes"
        con.execute("INSERT OR REPLACE INTO run_binaries(run_id, binary_id, status, seconds, error, "
                    "shift, gt_functions, predicted, matched) VALUES(?,?,?,?,?,?,?,?,?)",
                    (run_id, db.upsert_binary(con, b), status, None, err, stats.get("shift"),
                     stats.get("gt_functions"), stats.get("predicted"), stats.get("matched")))
    con.execute("UPDATE runs SET finished=? WHERE id=?", (time.strftime("%Y-%m-%dT%H:%M:%S"), run_id))
    con.commit()
    return run_id


def load_thresholds(path: Path) -> dict:
    return tomllib.loads(path.read_text())


def paired(con, a: int, b: int, eps: float = 1e-9) -> dict:
    """Per metric over the per-function scores (binary totals excluded): how many functions
    run `a` scored, how many both scored, the means over the pairs, and the functions that
    got worse, better, or lost the score in `b`."""
    direction = report._direction(con)
    out: dict[str, dict] = {}
    for metric, n in con.execute(
            "SELECT r.metric, count(*) FROM results r JOIN functions f ON f.id = r.function_id "
            "WHERE r.run_id = ? AND f.key <> ? AND r.value IS NOT NULL GROUP BY r.metric", (a, BINARY_KEY)):
        out[metric] = {"n_a": n, "n": 0, "sum_a": 0.0, "sum_b": 0.0, "improved": 0, "worse": 0,
                       "missing": 0, "higher_is_better": direction.get(metric), "regressions": []}
    rows = con.execute(
        "SELECT ra.metric, b.corpus_id, f.name, ra.value, rb.value FROM results ra "
        "JOIN functions f ON f.id = ra.function_id JOIN binaries b ON b.id = f.binary_id "
        "LEFT JOIN results rb ON rb.function_id = ra.function_id AND rb.metric = ra.metric AND rb.run_id = ? "
        "WHERE ra.run_id = ? AND f.key <> ? AND ra.value IS NOT NULL", (b, a, BINARY_KEY))
    for metric, binary, fname, va, vb in rows:
        e = out[metric]
        if vb is None:
            e["missing"] += 1
            e["regressions"].append({"binary": binary, "function": fname, "a": va, "b": None})
            continue
        e["n"] += 1
        e["sum_a"] += va
        e["sum_b"] += vb
        hib, delta = e["higher_is_better"], vb - va
        if hib is None or abs(delta) <= eps:
            continue
        if (delta > 0) == bool(hib):
            e["improved"] += 1
        else:
            e["worse"] += 1
            e["regressions"].append({"binary": binary, "function": fname, "a": va, "b": vb})
    for e in out.values():
        e["mean_a"] = round(e["sum_a"] / e["n"], 4) if e["n"] else None
        e["mean_b"] = round(e["sum_b"] / e["n"], 4) if e["n"] else None
    return out


def gate(con, base_ref, head_ref, thresholds: dict) -> dict:
    """The merge gate. A function that had a correctness metric and loses it (a worse value,
    or no value at all in the head run) is a regression; a quality mean may not move the
    wrong way past its tolerance. `passed` is the verdict."""
    a, b = finished_run(con, base_ref), finished_run(con, head_ref)
    per = paired(con, a, b)
    corr = thresholds.get("correctness", {})
    qual = thresholds.get("quality", {})
    failures, regressions = [], {}
    for metric in corr.get("metrics", []):
        e = per.get(metric)
        if e is None:
            continue
        lost = e["worse"] + e["missing"]
        if lost > corr.get("max_regressions", 0):
            failures.append(f"{metric}: {e['worse']} function(s) worse, {e['missing']} lost the score")
            regressions[metric] = e["regressions"][:50]
    tolerance = qual.get("tolerance_pct", 0.0)
    for metric in qual.get("metrics", []):
        e = per.get(metric)
        if e is None:
            continue
        if e["missing"]:
            failures.append(f"{metric}: {e['missing']} function(s) lost the score")
            regressions[metric] = e["regressions"][:50]
            continue
        if not e["n"]:
            continue
        ma, mb, hib = e["mean_a"], e["mean_b"], e["higher_is_better"]
        if ma == 0:
            worse = (mb < 0) if hib else (mb > 0)
            pct = 100.0 if worse else 0.0
        else:
            pct = (mb - ma) / abs(ma) * 100.0
            worse = pct < -tolerance if hib else pct > tolerance
        if worse:
            failures.append(f"{metric}: mean {ma} -> {mb} ({pct:+.1f}%, tolerance {tolerance}%)")
            regressions[metric] = e["regressions"][:50]
    return {"passed": not failures, "failures": failures, "regressions": regressions,
            "base": report.run_info(con, a), "head": report.run_info(con, b),
            "metrics": {k: {kk: v[kk] for kk in ("n", "mean_a", "mean_b", "improved", "worse", "missing")}
                        for k, v in per.items()}}


def vs_ida(con, unlace_ref, ida_ref) -> dict:
    """Per metric: unlace and IDA means over the functions both scored, and how many
    functions unlace is better or worse on."""
    u, i = finished_run(con, unlace_ref), finished_run(con, ida_ref)
    per = paired(con, i, u)
    out = {}
    for metric, e in per.items():
        out[metric] = {"n": e["n"], "ida": e["mean_a"], "unlace": e["mean_b"],
                       "comparable": metric not in UNLACE_ONLY,
                       "unlace_better": e["improved"], "unlace_worse": e["worse"],
                       "higher_is_better": e["higher_is_better"],
                       "worst_vs_ida": e["regressions"][:5]}
    return {"unlace_run": report.run_info(con, u), "ida_run": report.run_info(con, i), "metrics": out}


def summary_toml(cmp: dict, corpus_note: str) -> str:
    """The committed summary: unlace vs IDA means per metric (no code, no pseudocode)."""
    lines = ["# unlace vs Hex-Rays on the oracle corpus, per metric.",
             "# Written by `python3 -m scripts.oracle report --write-summary`; do not edit by hand.",
             f"# corpus: {corpus_note}",
             f"# unlace git rev: {cmp['unlace_run'].get('git_rev')}",
             ""]
    for metric, e in sorted(cmp["metrics"].items()):
        if e["higher_is_better"] is None or not e["comparable"] or not e["n"]:
            continue
        lines += [f"[{metric}]",
                  f"n = {e['n']}",
                  f"unlace = {e['unlace']}",
                  f"ida = {e['ida']}",
                  f"unlace_better = {e['unlace_better']}",
                  f"unlace_worse = {e['unlace_worse']}",
                  f"higher_is_better = {'true' if e['higher_is_better'] else 'false'}",
                  ""]
    return "\n".join(lines)


def markdown(gate_result: dict) -> str:
    """A short table for the CI job summary."""
    head = "PASS" if gate_result["passed"] else "FAIL"
    rows = [f"### Oracle gate: {head}", ""]
    for f in gate_result["failures"]:
        rows.append(f"- {f}")
    rows += ["", "| metric | n | base | head | improved | worse | lost |", "|---|---|---|---|---|---|---|"]
    for k, v in sorted(gate_result["metrics"].items()):
        rows.append(f"| {k} | {v['n']} | {v['mean_a']} | {v['mean_b']} | {v['improved']} | "
                    f"{v['worse']} | {v['missing']} |")
    return "\n".join(rows) + "\n"
