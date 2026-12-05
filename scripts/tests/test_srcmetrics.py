"""Source-side counters of the corpus gate (scripts/quality/srcmetrics.py)."""
import unittest

from scripts.quality import srcmetrics

SOURCE = r"""#include <stdio.h>
/* int commented_out(int a) { return a; } */
struct pair { int a, b; };
static int helper(int x);
uint32_t fnv1a(const char *s) {
    uint32_t h = 2166136261u; // seed
    for (; *s; s++) {
        h ^= (uint8_t)*s;
    }
    return h;
}

int apply(int (*fn)(int, int),
          int x, int y)
{
    return fn(x, y);
}

void noargs(void) {}

const char *name(void) { return "a { b"; }
"""


class SourceFunctions(unittest.TestCase):
    def test_finds_every_definition_and_nothing_else(self):
        found = srcmetrics.source_functions(SOURCE)
        self.assertEqual(sorted(found), ["apply", "fnv1a", "name", "noargs"])

    def test_arity_counts_top_level_parameters_only(self):
        found = srcmetrics.source_functions(SOURCE)
        self.assertEqual({k: v["arity"] for k, v in found.items()},
                         {"fnv1a": 1, "apply": 3, "noargs": 0, "name": 0})

    def test_lines_skip_comments_and_blanks_and_cover_the_signature_to_the_closing_brace(self):
        found = srcmetrics.source_functions(SOURCE)
        self.assertEqual(found["fnv1a"]["lines"], 7)
        self.assertEqual(found["apply"]["lines"], 5)
        self.assertEqual(found["noargs"]["lines"], 1)

    def test_a_brace_inside_a_string_does_not_end_the_body(self):
        self.assertEqual(srcmetrics.source_functions(SOURCE)["name"]["lines"], 1)

    def test_a_prototype_and_a_macro_are_not_definitions(self):
        text = "int proto(int a);\n#define F(x) { x }\nint real(int a) { return a; }\n"
        self.assertEqual(sorted(srcmetrics.source_functions(text)), ["real"])


PRINTED = """// Recovered composite layouts
struct s { int a; };
unsigned int sub_401136(char *a0,int a1)
{
  int v1; // temp
  if (a1) {
    goto L1;
  }
  v1 = 0; // not a goto
L1:
  return 0;
}"""


class PrintedFunction(unittest.TestCase):
    def test_the_type_preamble_above_the_signature_is_skipped(self):
        self.assertTrue(srcmetrics.function_text(PRINTED).startswith("unsigned int sub_401136("))

    def test_printed_arity_reads_the_signature(self):
        self.assertEqual(srcmetrics.printed_arity(PRINTED), 2)
        self.assertEqual(srcmetrics.printed_arity("void f(void)\n{\n}"), 0)
        self.assertEqual(srcmetrics.printed_arity("int g(int (*cb)(int,int),...)\n{\n}"), 2)

    def test_printed_lines_count_code_lines_from_the_signature(self):
        self.assertEqual(srcmetrics.printed_lines(PRINTED), 10)

    def test_gotos_are_counted_in_code_not_in_comments(self):
        self.assertEqual(srcmetrics.count_gotos(PRINTED), 1)
        self.assertEqual(srcmetrics.count_gotos("void f(void)\n{\n  // goto L;\n}"), 0)


if __name__ == "__main__":
    unittest.main()
