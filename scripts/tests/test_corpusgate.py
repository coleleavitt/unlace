"""The corpus gate (scripts/quality/corpusgate.py): regressions fail, improvements are noted, A/B deltas rank."""
import json
import tempfile
import unittest
from pathlib import Path

from scripts.quality import corpusgate


def record(function, **counters):
    base = {"config": "x86_64-gcc", "case": "corpus/p", "function": function, "lines": 10, "src_lines": 5}
    base.update({name: 0 for name in corpusgate.GATED})
    base.update(counters)
    return base


def metrics(*records):
    return {corpusgate.key(r): {k: v for k, v in r.items() if k in corpusgate.REPORTED + ("src_lines",)}
            for r in records}


class Gate(unittest.TestCase):
    def test_a_counter_that_rose_fails_the_gate(self):
        base = metrics(record("f", gotos=1))
        failures, _ = corpusgate.check(base, metrics(record("f", gotos=2)))
        self.assertEqual(failures, ["REGRESSED x86_64-gcc corpus/p.f gotos: 1 -> 2"])

    def test_a_counter_that_fell_is_a_note_not_a_failure(self):
        base = metrics(record("f", dead_stores=3))
        failures, notes = corpusgate.check(base, metrics(record("f", dead_stores=1)))
        self.assertEqual(failures, [])
        self.assertEqual(notes, ["IMPROVED x86_64-gcc corpus/p.f dead_stores: 3 -> 1 (re-pin with the pin command)"])

    def test_a_function_that_vanished_fails_and_a_new_one_is_a_note(self):
        base = metrics(record("f"), record("g"))
        failures, notes = corpusgate.check(base, metrics(record("f"), record("h")))
        self.assertEqual(failures, ["MISSING x86_64-gcc corpus/p.g: in the baseline, not in this run"])
        self.assertEqual(notes, ["NEW x86_64-gcc corpus/p.h (pin it with the pin command)"])

    def test_more_printed_lines_alone_do_not_fail_one_function_but_the_ratio_does(self):
        base = metrics(record("f", lines=10))
        self.assertEqual(corpusgate.check(base, metrics(record("f", lines=10)))[0], [])
        failures, _ = corpusgate.check(base, metrics(record("f", lines=11)))
        self.assertEqual(failures, ["REGRESSED x86_64-gcc lines per source line: 2.000 -> 2.200 (tolerance 2%)"])

    def test_identical_runs_pass(self):
        base = metrics(record("f", gotos=1, lines=12))
        self.assertEqual(corpusgate.check(base, base), ([], []))


class Reports(unittest.TestCase):
    def test_compare_ranks_the_biggest_mover_first_and_totals_each_counter(self):
        a = metrics(record("f", gotos=4, dead_stores=1), record("g", gotos=1))
        b = metrics(record("f", gotos=1, dead_stores=2), record("g", gotos=1))
        report = corpusgate.compare(a, b)
        self.assertIn("2 functions in both runs, 2 counter changes", report)
        self.assertIn("gotos              better 1    worse 0    net -3", report)
        self.assertIn("dead_stores        better 0    worse 1    net +1", report)
        self.assertLess(report.index("4 -> 1"), report.index("1 -> 2"))

    def test_pin_and_load_round_trip_through_toml(self):
        base = metrics(record("f", gotos=1), record("g", register_carriers=2))
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "metrics.toml"
            path.write_text(corpusgate.dump_toml(base))
            self.assertEqual(corpusgate.load(path), base)

    def test_load_reads_the_metrics_json_a_run_writes(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "m.json"
            path.write_text(json.dumps([record("f", gotos=2)]))
            self.assertEqual(corpusgate.load(path)["x86_64-gcc corpus/p.f"]["gotos"], 2)


if __name__ == "__main__":
    unittest.main()
