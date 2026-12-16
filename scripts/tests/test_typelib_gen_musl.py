import importlib.util
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace

SPEC = importlib.util.spec_from_file_location(
    "gen_musl", Path(__file__).resolve().parents[1] / "typelib" / "gen_musl.py")
gen_musl = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(gen_musl)


class ConstantsTests(unittest.TestCase):
    def test_a_32_bit_target_emits_long(self):
        asm = "unlace_layout:\n\t.long\t4\n\t.long\t8\n"
        self.assertEqual(gen_musl.constants(asm, "unlace_layout"), ["4", "8"])

    def test_a_64_bit_target_emits_quad(self):
        asm = "unlace_layout:\n\t.quad\t16\n"
        self.assertEqual(gen_musl.constants(asm, "unlace_layout"), ["16"])


class NestedRecordTests(unittest.TestCase):
    def test_a_nested_record_takes_its_reserved_parents_restriction(self):
        model = SimpleNamespace(
            typedefs={}, functions={},
            records={"__p": ("struct", "struct __p", []),
                     "__p__u": ("union", "__typeof__(((struct __p *)0)->u)", [])},
            outermost={"__p__u": "__p"})
        layouts = {"__p": (8, 8, []), "__p__u": (4, 4, [])}
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "lib.ktl"
            gen_musl.write_library(model, layouts, {"S __p": "8 8"}, "x86_64", out)
            lines = out.read_text().splitlines()
        self.assertIn("U __p__u m 4 4", lines)


if __name__ == "__main__":
    unittest.main()
