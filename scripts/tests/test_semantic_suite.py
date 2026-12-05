"""The pure helpers of tools/semantic (run.py, corpus.py): baseline merging, symbol-name reduction, the
corpus export split. The compile-and-run checks themselves need gcc, a built unlace and a box."""
import struct
import sys
import tempfile
import unittest
from pathlib import Path

SEMANTIC = Path(__file__).resolve().parents[2] / "tools" / "semantic"
sys.path.insert(0, str(SEMANTIC))
import corpus  # noqa: E402
import run  # noqa: E402


class Baseline(unittest.TestCase):
    def test_a_subset_run_replaces_only_its_own_rows(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "baseline.toml"
            run.write_outcomes(path, {
                "x86_64-gcc O0 arrays.fill_grid": "nocompile",
                "x86_64-gcc O2 arrays.fill_grid": "nocompile",
                "x86_64-gcc O2 loops.nested": "pass",
                "aarch64-zig O0 arrays.fill_grid": "pass",
            })
            merged = run.merge_outcomes(path, {"x86_64-gcc O2 arrays.fill_grid": "pass"})
        self.assertEqual(merged, {
            "x86_64-gcc O0 arrays.fill_grid": "nocompile",
            "x86_64-gcc O2 arrays.fill_grid": "pass",
            "x86_64-gcc O2 loops.nested": "pass",
            "aarch64-zig O0 arrays.fill_grid": "pass",
        })

    def test_a_missing_baseline_is_just_this_run(self):
        self.assertEqual(run.merge_outcomes("/nonexistent/baseline.toml", {"c O2 a.f": "pass"}), {"c O2 a.f": "pass"})

    def test_the_corpus_rows_use_the_corpus_case_name(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "baseline.toml"
            run.write_outcomes(path, {"x86_64-gcc O2 corpus/bst.insert": "wrong", "x86_64-gcc O2 corpus/bst.find": "pass",
                                       "x86_64-gcc O2 corpus/sha256.sha256_init": "pass"})
            merged = run.merge_outcomes(path, {"x86_64-gcc O2 corpus/bst.insert": "pass"})
        self.assertEqual(merged["x86_64-gcc O2 corpus/bst.insert"], "pass")
        self.assertNotIn("x86_64-gcc O2 corpus/bst.find", merged)
        self.assertEqual(merged["x86_64-gcc O2 corpus/sha256.sha256_init"], "pass")


def elf_with_symbols(names_values):
    """A minimal little-endian ELF64 with a .symtab holding the given (name, value) function symbols."""
    strtab = b"\0" + b"\0".join(n.encode() for n, _ in names_values) + b"\0"
    offsets, at = [], 1
    for n, _ in names_values:
        offsets.append(at)
        at += len(n) + 1
    symtab = b"\0" * 24 + b"".join(struct.pack("<IBBHQQ", off, 2, 0, 1, v, 4) for off, (_, v) in zip(offsets, names_values))
    shstr = b"\0.symtab\0.strtab\0.shstrtab\0"
    body = symtab + strtab + shstr
    base = 64
    shoff = base + len(body)
    sh = [b"\0" * 64]
    sh.append(struct.pack("<IIQQQQIIQQ", 1, 2, 0, 0, base, len(symtab), 2, 0, 8, 24))
    sh.append(struct.pack("<IIQQQQIIQQ", 9, 3, 0, 0, base + len(symtab), len(strtab), 0, 0, 1, 0))
    sh.append(struct.pack("<IIQQQQIIQQ", 17, 3, 0, 0, base + len(symtab) + len(strtab), len(shstr), 0, 0, 1, 0))
    header = b"\x7fELF" + bytes([2, 1, 1]) + b"\0" * 9 + struct.pack("<HHIQQQIHHHHHH", 2, 62, 1, 0, 0, shoff, 0, 64, 0, 0, 64, 4, 3)
    return header + body + b"".join(sh)


class Symbols(unittest.TestCase):
    def test_a_symbol_that_is_no_identifier_resolves_by_its_reduced_name(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "img"
            path.write_bytes(elf_with_symbols([("CSWTCH.2", 0x402090), ("plain", 0x401000), ("x.part.0", 0x401100)]))
            image = run.Elf(path)
        self.assertEqual(image.reduced_names(), {"CSWTCH_2": 0x402090, "x_part_0": 0x401100})


EXPORT = """#include "orig.h"
// Function: sub_401136 @ 0x401136
int sub_401136(int a0)
{
  return a0;
}

// Function: main @ 0x401150
int main(void)
{
  return 0;
}
"""


class CorpusExport(unittest.TestCase):
    def test_the_export_is_split_by_address_not_by_name(self):
        chunks = corpus.split_by_address(EXPORT)
        self.assertEqual(sorted(chunks), [0x401136, 0x401150])
        self.assertEqual(chunks[0x401136][0], "sub_401136")
        self.assertTrue(chunks[0x401136][1].startswith("int sub_401136(int a0)"))

    def test_every_program_of_the_corpus_manifest_exists_and_is_unique(self):
        programs = corpus.load_programs(SEMANTIC.parents[1] / "tests" / "corpus")
        self.assertEqual(len(programs), 25)
        self.assertEqual(len({p["name"] for p in programs}), 25)
        for p in programs:
            for source in p["sources"]:
                self.assertTrue((SEMANTIC.parents[1] / "tests" / "corpus" / source).is_file(), source)


if __name__ == "__main__":
    unittest.main()
