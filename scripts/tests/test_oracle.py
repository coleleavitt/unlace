"""The oracle gate: a lost correctness metric or a quality mean past tolerance fails it."""
from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

from scripts.oracle import oracle
from scripts.quality import corpus, db

THRESHOLDS = {
    "correctness": {"metrics": ["decompiled"], "max_regressions": 0},
    "quality": {"metrics": ["gotos"], "tolerance_pct": 10.0},
}


class GateTest(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.con = oracle.connect(Path(self.dir.name) / "o.sqlite")
        bid = db.upsert_binary(self.con, {"id": "u/c/x"})
        self.fids = [db.upsert_function(self.con, bid, f"k{i}", f"f{i}", i, 1, None) for i in range(4)]

    def tearDown(self):
        self.con.close()
        self.dir.cleanup()

    def run_with(self, label: str, tool: str, values: dict[str, list[float]]) -> int:
        run = db.new_run(self.con, label=label, tool=tool)
        for metric, vals in values.items():
            self.con.executemany("INSERT INTO results(run_id, function_id, metric, value) VALUES(?,?,?,?)",
                                 [(run, f, metric, v) for f, v in zip(self.fids, vals)])
        self.con.commit()
        return run

    def test_identical_runs_pass(self):
        vals = {"decompiled": [1, 1, 1, 1], "gotos": [1, 0, 2, 1]}
        a, b = self.run_with("a", "unlace", vals), self.run_with("b", "unlace", vals)
        self.assertTrue(oracle.gate(self.con, a, b, THRESHOLDS)["passed"])

    def test_one_lost_decompile_fails(self):
        a = self.run_with("a", "unlace", {"decompiled": [1, 1, 1, 1]})
        b = self.run_with("b", "unlace", {"decompiled": [1, 0, 1, 1]})
        result = oracle.gate(self.con, a, b, THRESHOLDS)
        self.assertFalse(result["passed"])
        self.assertIn("decompiled", result["regressions"])

    def test_quality_within_tolerance_passes_and_past_it_fails(self):
        a = self.run_with("a", "unlace", {"gotos": [10, 10, 10, 10]})
        within = self.run_with("b", "unlace", {"gotos": [10, 10, 10, 13]})
        past = self.run_with("c", "unlace", {"gotos": [10, 10, 10, 20]})
        self.assertTrue(oracle.gate(self.con, a, within, THRESHOLDS)["passed"])
        self.assertFalse(oracle.gate(self.con, a, past, THRESHOLDS)["passed"])

    def test_vs_ida_marks_unlace_only_metrics(self):
        ida = self.run_with("ida", "ida", {"gotos": [2, 2, 2, 2], "warnings": [0, 0, 0, 0]})
        unl = self.run_with("u", "unlace", {"gotos": [1, 1, 1, 1], "warnings": [1, 1, 1, 1]})
        cmp = oracle.vs_ida(self.con, unl, ida)
        self.assertTrue(cmp["metrics"]["gotos"]["comparable"])
        self.assertFalse(cmp["metrics"]["warnings"]["comparable"])
        self.assertNotIn("[warnings]", oracle.summary_toml(cmp, "test"))


class ProbeTest(unittest.TestCase):
    def test_a_stdin_reading_command_does_not_wait_on_the_callers_stdin(self):
        # The compiler probe compiles `-`; with the caller's stdin left open it hung to its timeout.
        self.assertEqual(corpus._run(["cat"], timeout=5).returncode, 0)


if __name__ == "__main__":
    unittest.main()
