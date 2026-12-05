"""The [[baseline]] half of the golden triage ledger (scripts/check_golden_triage.py): docs/baseline.json
is never re-pinned without a classified row."""
import json
import tempfile
import unittest
from pathlib import Path

from scripts import check_golden_triage as gate


def root_with(passing, footer):
    d = tempfile.TemporaryDirectory()
    path = Path(d.name) / "docs"
    path.mkdir()
    (path / "baseline.json").write_text(json.dumps({"data_footer": footer, "passing": sorted(passing)}))
    return d


def row(key, cls, reason="why", next_action="what next"):
    return {"key": key, "class": cls, "reason": reason, "next_action": next_action}


class BaselineRows(unittest.TestCase):
    def test_a_clean_baseline_needs_no_rows(self):
        with root_with({"data:A #1", "data:A #2"}, [2, 2]) as d:
            self.assertEqual(gate.baseline_errors(Path(d), {}), [])

    def test_a_key_dropped_from_the_passing_list_needs_a_row(self):
        with root_with({"data:A #1"}, [1, 1]) as d:
            errors = gate.baseline_errors(Path(d), {}, {"data:A #1", "data:A #2"})
        self.assertEqual(len(errors), 1)
        self.assertIn("key 'data:A #2' left the passing list with no [[baseline]] row", errors[0])

    def test_a_retired_key_with_a_reason_is_accepted(self):
        ledger = {"baseline": [row("data:A #2", "stale-golden")]}
        with root_with({"data:A #1"}, [1, 1]) as d:
            self.assertEqual(gate.baseline_errors(Path(d), ledger, {"data:A #1", "data:A #2"}), [])

    def test_a_row_without_a_reason_or_next_action_is_rejected(self):
        ledger = {"baseline": [row("data:A #2", "stale-golden", reason=" ", next_action="")]}
        with root_with({"data:A #1"}, [1, 1]) as d:
            errors = gate.baseline_errors(Path(d), ledger)
        self.assertEqual(sorted(e.split(": ", 1)[1] for e in errors), ["missing next_action", "missing reason"])

    def test_a_row_for_a_key_the_baseline_still_pins_is_rejected(self):
        ledger = {"baseline": [row("data:A #1", "stale-golden")]}
        with root_with({"data:A #1"}, [1, 1]) as d:
            errors = gate.baseline_errors(Path(d), ledger)
        self.assertEqual(len(errors), 1)
        self.assertIn("is in docs/baseline.json passing", errors[0])

    def test_exact_pass_is_not_a_baseline_row_class(self):
        ledger = {"baseline": [row("data:A #2", "exact-pass")]}
        with root_with({"data:A #1"}, [1, 1]) as d:
            self.assertIn("exact-pass is the passing list itself", gate.baseline_errors(Path(d), ledger)[0])

    def test_the_footer_failure_count_must_equal_the_producer_bug_rows(self):
        with root_with({"data:A #1"}, [3, 1]) as d:
            errors = gate.baseline_errors(Path(d), {"baseline": [row("data:A #2", "producer-bug")]})
        self.assertEqual(len(errors), 1)
        self.assertIn("data_footer [3, 1] means 2 failing assertions, but tests/golden/triage.toml has 1", errors[0])
        with root_with({"data:A #1"}, [2, 1]) as d:
            self.assertEqual(gate.baseline_errors(Path(d), {"baseline": [row("data:A #2", "producer-bug")]}), [])


def parity(*assertions, absent=()):
    return {"assertion": [{"corpus": "tests/datatests", "key": k, "status": s} for k, s in assertions],
            "absent": [{"corpus": "tests/datatests", "key": k} for k in absent]}


class ParityRun(unittest.TestCase):
    def test_a_failing_assertion_needs_a_producer_bug_row(self):
        errors = gate.parity_errors({}, parity(("data:A #1", "pass"), ("data:A #2", "fail")))
        self.assertEqual(errors, ["'data:A #2' fails the parity run and has no producer-bug [[baseline]] row in tests/golden/triage.toml"])

    def test_a_pinned_key_no_assertion_produces_needs_a_row_too(self):
        errors = gate.parity_errors({}, parity(("data:A #1", "pass"), absent=["data:A #9"]))
        self.assertEqual(len(errors), 1)
        self.assertIn("'data:A #9' fails the parity run", errors[0])

    def test_a_producer_bug_row_is_stale_once_the_assertion_passes(self):
        ledger = {"baseline": [row("data:A #2", "producer-bug")]}
        errors = gate.parity_errors(ledger, parity(("data:A #2", "pass")))
        self.assertEqual(errors, ["tests/golden/triage.toml [baseline data:A #2]: stale, the assertion no longer fails"])

    def test_a_retired_key_must_be_gone_from_the_corpus(self):
        ledger = {"baseline": [row("data:A #2", "stale-golden")]}
        self.assertEqual(gate.parity_errors(ledger, parity(("data:A #1", "pass"))), [])
        errors = gate.parity_errors(ledger, parity(("data:A #2", "pass")))
        self.assertEqual(errors, ["tests/golden/triage.toml [baseline data:A #2]: retired, but the corpus still has an assertion with this key"])

    def test_stage_assertions_are_not_baseline_keys(self):
        stage = {"assertion": [{"corpus": "tests/stages", "key": "x", "status": "fail"}]}
        self.assertEqual(gate.parity_errors({}, stage), [])


if __name__ == "__main__":
    unittest.main()
