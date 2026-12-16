import importlib.util
import subprocess
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("check_phases_toml", ROOT / "tools" / "check_phases_toml.py")
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

ROW = {
    "option": "foo-bar", "values": "on|off", "default": "off", "destructive": False,
    "phase": "P3", "subphase": "s", "strength": "HINT", "rewind": "P3", "issue": "i",
    "summary": "s", "use_when": "u", "example": "option foo-bar on", "source_decompiler": "unlace",
    "inspiration": "i", "change_kind": "c", "tier": "transform", "symptoms": "x",
}


def doc(*rows, **tables):
    return {"group": [], "subphase": [], "surface": [], "settable": list(rows), **tables}


class CheckPhasesTomlTests(unittest.TestCase):
    def test_a_valid_row_passes(self):
        self.assertEqual(check.problems(doc(dict(ROW))), [])

    def test_a_missing_settable_table_fails(self):
        d = doc()
        del d["settable"]
        self.assertIn("missing [[settable]] table", check.problems(d))

    def test_names_with_one_rust_field_collide(self):
        bad = check.problems(doc(dict(ROW), {**ROW, "option": "foo_bar"}))
        self.assertTrue(any("same Rust field" in b for b in bad), bad)

    def test_an_unknown_field_fails(self):
        bad = check.problems(doc({**ROW, "summry": "typo"}))
        self.assertIn("foo-bar: unknown field summry", bad)

    def test_live_values_must_be_strings(self):
        bad = check.problems(doc({**ROW, "live_field": "f", "live_true": True, "live_false": 0}))
        self.assertIn("foo-bar: live_true must be a string, got bool", bad)
        self.assertIn("foo-bar: live_false must be a string, got int", bad)

    def test_the_catalog_on_main_passes(self):
        done = subprocess.run([sys.executable, str(ROOT / "tools" / "check_phases_toml.py")],
                              cwd=ROOT, capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stdout)


if __name__ == "__main__":
    unittest.main()
