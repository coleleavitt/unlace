"""Positive and negative cases for the text-level counters in textmetrics.

Each C snippet is written by hand from the counter's definition, so a counter
that never fires on its own shape fails here instead of reading 0 on a corpus.
"""
from __future__ import annotations

import unittest

from . import textmetrics


def _count(body: str, name: str) -> int:
    return textmetrics.measure(body)[name]


class PositiveCases(unittest.TestCase):
    def test_dead_store_written_never_read(self):
        body = (
            "int f(int a) {\n"
            "  int x;\n"
            "  x = a + 1;\n"
            "  return a;\n"
            "}\n"
        )
        self.assertEqual(_count(body, "dead_stores"), 1)

    def test_dead_store_clear_when_read(self):
        body = (
            "int f(int a) {\n"
            "  int x;\n"
            "  x = a + 1;\n"
            "  return x;\n"
            "}\n"
        )
        self.assertEqual(_count(body, "dead_stores"), 0)

    def test_raw_stack_access(self):
        body = (
            "long f(void) {\n"
            "  long v;\n"
            "  v = *(long *)(rsp + 8);\n"
            "  return v;\n"
            "}\n"
        )
        self.assertEqual(_count(body, "raw_stack_accesses"), 1)

    def test_flag_variable_by_comment(self):
        body = (
            "int f(void) {\n"
            "  int c; // CF\n"
            "  if (c) return 1;\n"
            "  return 0;\n"
            "}\n"
        )
        self.assertEqual(_count(body, "flag_vars"), 1)

    def test_empty_block(self):
        body = (
            "void f(int a) {\n"
            "  if (a) {}\n"
            "}\n"
        )
        self.assertEqual(_count(body, "empty_blocks"), 1)

    def test_register_carrier_by_comment(self):
        body = (
            "long f(void) {\n"
            "  long r; // rax\n"
            "  return r;\n"
            "}\n"
        )
        self.assertEqual(_count(body, "register_carriers"), 1)

    def test_leaked_temp_by_tmp_comment(self):
        body = (
            "long f(void) {\n"
            "  long v; // tmp\n"
            "  v = 1;\n"
            "  return v;\n"
            "}\n"
        )
        self.assertEqual(_count(body, "leaked_temps"), 1)


class CleanFunction(unittest.TestCase):
    def test_every_counter_is_zero(self):
        body = (
            "int f(int a, int b) {\n"
            "  int s;\n"
            "  s = a + b;\n"
            "  return s;\n"
            "}\n"
        )
        self.assertEqual({k: v for k, v in textmetrics.measure(body).items() if v}, {})


if __name__ == "__main__":
    unittest.main()
