"""Hex-Rays decompiles, scoring, the merge gate and the IDA comparison."""
from __future__ import annotations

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
# them not comparable.
UNLACE_ONLY = {"local_type_f1", "local_count_err", "warnings", "addr_coverage", "undefined_vars",
               "unstructured_gotos", "txt_leaked_temps", "leaked_temp_decls"}

VIEWS = """
CREATE VIEW IF NOT EXISTS latest_runs AS
  SELECT tool, max(id) AS run_id FROM runs GROUP BY tool;
CREATE VIEW IF NOT EXISTS vs_ida AS
  SELECT b.corpus_id AS binary, b.compiler, b.opt, b.arch, f.name AS function, r.metric,
         r.value AS unlace, i.value AS ida, m.higher_is_better
  FROM results r
  JOIN results i ON i.function_id = r.function_id AND i.metric = r.metric
       AND i.run_id = (SELECT run_id FROM latest_runs WHERE tool = 'ida')
  JOIN functions f ON f.id = r.function_id JOIN binaries b ON b.id = f.binary_id
  LEFT JOIN metrics m ON m.name = r.metric
  WHERE r.run_id = (SELECT run_id FROM latest_runs WHERE tool = 'unlace');
CREATE VIEW IF NOT EXISTS unlace_worse_than_ida AS
  SELECT * FROM vs_ida
  WHERE (higher_is_better = 1 AND unlace < ida) OR (higher_is_better = 0 AND unlace > ida);
"""


def connect(path: Path):
    con = db.connect(path)
    con.executescript(VIEWS)
    return con


def _workdir(out: Path, b: dict) -> Path:
    return out / b["id"].replace("/", "__")


def ida_python() -> str:
    return os.environ.get("ORACLE_IDA_PYTHON", sys.executable)


def decompile_with_ida(bins: list[dict], out: Path, jobs: int, timeout: int,
                       unlace: str | None) -> dict:
    """Hex-Rays every binary into `out/<id>/ida.json` (+ the .i64 and its idb export)."""
    out.mkdir(parents=True, exist_ok=True)

    def work(b: dict) -> tuple[str, str | None]:
        wd = _workdir(out, b)
        doc = wd / "ida.json"
        if doc.is_file():
            return b["id"], None
        wd.mkdir(parents=True, exist_ok=True)
        copy = wd / Path(b["stripped"]).name
        shutil.copyfile(b["stripped"], copy)
        try:
            p = subprocess.run([ida_python(), str(IDA_SCRIPT), str(copy), str(doc)],
                               capture_output=True, text=True, timeout=timeout, cwd=wd)
        except subprocess.TimeoutExpired:
            return b["id"], f"timeout after {timeout}s"
        if p.returncode != 0 or not doc.is_file():
            return b["id"], f"exit {p.returncode}: {p.stderr.strip()[-300:]}"
        i64 = copy.with_name(copy.name + ".i64")
        if unlace and i64.is_file():
            subprocess.run([unlace, "idb", "export-sqlite", str(i64), str(wd / "ida.sqlite"),
                            "--force"], capture_output=True, timeout=timeout)
        return b["id"], None

    with ThreadPoolExecutor(max_workers=max(1, jobs)) as pool:
        results = list(pool.map(work, bins))
    failed = {i: e for i, e in results if e}
    return {"binaries": len(bins), "failed": failed}


def ingest_ida(con, bins: list[dict], out: Path, label: str) -> int:
    """Score every `ida.json` under `out` as one run with tool 'ida'."""
    run_id = db.new_run(con, label=label, tool="ida", started=time.strftime("%Y-%m-%dT%H:%M:%S"),
                        options=[], extra_args=[], note=f"Hex-Rays via idalib, {out}")
    for b in bins:
        gt = json.loads(Path(b["gt"]).read_text())
        doc_path = _workdir(out, b) / "ida.json"
        if doc_path.is_file():
            doc = json.loads(doc_path.read_text())
            cards, stats = runner.score_binary(gt, doc)
            status, err = "ok", None
        else:
            doc, stats, status, err = None, {}, "failed", "no ida.json"
            cards = {k: {"found": 0.0} for k in gt["functions"]}
        runner._store(con, run_id, b, gt, cards, doc, keep_code=False)
        con.execute("INSERT OR REPLACE INTO run_binaries(run_id, binary_id, status, seconds, error, "
                    "shift, gt_functions, predicted, matched) VALUES(?,?,?,?,?,?,?,?,?)",
                    (run_id, db.upsert_binary(con, b), status, None, err, stats.get("shift"),
                     stats.get("gt_functions"), stats.get("predicted"), stats.get("matched")))
    con.execute("UPDATE runs SET finished=? WHERE id=?", (time.strftime("%Y-%m-%dT%H:%M:%S"), run_id))
    con.commit()
    return run_id


def load_thresholds(path: Path) -> dict:
    return tomllib.loads(path.read_text())


def gate(con, base_ref, head_ref, thresholds: dict) -> dict:
    """The merge gate: no function loses a correctness metric, and no quality total
    worsens by more than its tolerance. `passed` is the verdict."""
    cmp = report.compare(con, base_ref, head_ref, top=50)
    corr = thresholds.get("correctness", {})
    qual = thresholds.get("quality", {})
    failures = []
    regressions = {}
    for metric in corr.get("metrics", []):
        entry = cmp["metrics"].get(metric)
        if not entry:
            continue
        if entry["worse"] > corr.get("max_regressions", 0):
            failures.append(f"{metric}: {entry['worse']} function(s) regressed")
            regressions[metric] = entry["regressions"]
    tolerance = qual.get("tolerance_pct", 0.0)
    for metric in qual.get("metrics", []):
        entry = cmp["metrics"].get(metric)
        if not entry or entry["n"] == 0:
            continue
        a, b = entry["mean_a"], entry["mean_b"]
        hib = entry["higher_is_better"]
        if a == 0:
            worse = (b < 0) if hib else (b > 0)
            pct = 100.0 if worse else 0.0
        else:
            pct = (b - a) / abs(a) * 100.0
            worse = pct < -tolerance if hib else pct > tolerance
        if worse:
            failures.append(f"{metric}: mean {a} -> {b} ({pct:+.1f}%, tolerance {tolerance}%)")
            regressions[metric] = entry["regressions"]
    return {"passed": not failures, "failures": failures, "regressions": regressions,
            "base": cmp["a"], "head": cmp["b"],
            "metrics": {k: {kk: v[kk] for kk in ("n", "mean_a", "mean_b", "improved", "worse")}
                        for k, v in cmp["metrics"].items()}}


def vs_ida(con, unlace_ref, ida_ref) -> dict:
    """Per metric: unlace and IDA means over the functions both scored, and how many
    functions unlace is better, worse or equal on."""
    cmp = report.compare(con, ida_ref, unlace_ref, top=10)
    out = {}
    for metric, e in cmp["metrics"].items():
        out[metric] = {"n": e["n"], "ida": e["mean_a"], "unlace": e["mean_b"],
                       "comparable": metric not in UNLACE_ONLY,
                       "unlace_better": e["improved"], "unlace_worse": e["worse"],
                       "higher_is_better": e["higher_is_better"],
                       "worst_vs_ida": e["regressions"][:5]}
    return {"unlace_run": cmp["b"], "ida_run": cmp["a"], "metrics": out}


def summary_toml(cmp: dict, corpus_note: str) -> str:
    """The committed summary: unlace vs IDA means per metric (no code, no pseudocode)."""
    lines = ["# unlace vs Hex-Rays on the oracle corpus, per metric.",
             "# Written by `python3 -m scripts.oracle report --write-summary`; do not edit by hand.",
             f"# corpus: {corpus_note}",
             f"# unlace git rev: {cmp['unlace_run'].get('git_rev')}",
             ""]
    for metric, e in sorted(cmp["metrics"].items()):
        if e["higher_is_better"] is None or not e["comparable"]:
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
    rows += ["", "| metric | n | base | head | improved | worse |", "|---|---|---|---|---|---|"]
    for k, v in sorted(gate_result["metrics"].items()):
        rows.append(f"| {k} | {v['n']} | {v['mean_a']} | {v['mean_b']} | {v['improved']} | {v['worse']} |")
    return "\n".join(rows) + "\n"
