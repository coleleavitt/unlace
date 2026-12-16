import sqlite3
import unittest

from scripts.quality import cfg, db, metrics, report, runner, textmetrics, typeshape


SOURCE = """
int f(int *v, int n) {
    int s = 0;
    for (int i = 0; i < n; i++) {
        if (v[i] < 0 && n > 2)
            break;
        s += v[i];
    }
    switch (n) {
    case 1: s++; break;
    case 2: s--; /* fall */
    default: s = 0;
    }
    return s;
}
"""


class CfgTests(unittest.TestCase):
    def test_body_is_cut_at_the_declaration_line(self):
        body = cfg.function_body(SOURCE, 2)
        self.assertTrue(body.startswith("{") and body.endswith("}"))
        self.assertIn("switch", body)

    def test_counts_and_identity(self):
        g = cfg.build(cfg.function_body(SOURCE, 2))
        self.assertEqual(g["counts"]["loop"], 1)
        self.assertEqual(g["counts"]["switch"], 1)
        self.assertEqual(g["counts"]["case"], 2)
        self.assertEqual(cfg.ged(g, g), 0)

    def test_short_circuit_matches_nested_ifs(self):
        a = cfg.build("{ if (x && y) f(); g(); }")
        b = cfg.build("{ if (x) { if (y) { f(); } } g(); }")
        self.assertEqual(cfg.ged(a, b), 0)

    def test_constant_loops_have_no_condition_node(self):
        a = cfg.build("{ while (1) { if (x) break; y(); } }")
        b = cfg.build("{ for (;;) { if (x) break; y(); } }")
        self.assertEqual(cfg.ged(a, b), 0)

    def test_goto_and_noreturn_shape_edges(self):
        g = cfg.build("{ if (a) goto out; abort(); out: return; }")
        self.assertEqual(g["counts"]["goto"], 1)
        self.assertGreaterEqual(cfg.ged(g, cfg.build("{ return; }")), 1)

    def test_ged_is_at_least_the_lower_bound(self):
        a = cfg.build(cfg.function_body(SOURCE, 2))
        b = cfg.build("{ while (x) { y(); } return; }")
        self.assertGreaterEqual(cfg.ged(a, b), cfg.ged_lower_bound(a, b))

    def test_literals_and_comments_do_not_count(self):
        g = cfg.build('{ s = "if (x) { goto y; }"; /* while (1) */ return; }')
        self.assertEqual(g["counts"]["if"], 0)
        self.assertEqual(g["counts"]["loop"], 0)


class HeaderLayoutTests(unittest.TestCase):
    def test_struct_tagged_members_resolve_to_their_definitions(self):
        header = (
            "struct inner {\n    int a;\n    int b;\n};\n"
            "struct outer {\n    struct inner in;\n    struct outer *next;\n    struct inner pair[2];\n"
            "    long c;\n};\n")
        outer = typeshape.header_layouts(header)["outer"]
        self.assertTrue(outer["complete"])
        self.assertEqual([(f["offset"], f["size"]) for f in outer["fields"]],
                         [(0, 8), (8, 8), (16, 16), (32, 8)])
        self.assertEqual(outer["fields"][1]["pointee"], "outer")


class MetricTests(unittest.TestCase):
    def test_signature(self):
        ret, params, variadic = metrics.signature("unsigned int *sub_10(char *a0, long a1, ...)\n{\n}")
        self.assertEqual(ret, "unsigned int *")
        self.assertEqual(params, ["char *a0", "long a1"])
        self.assertTrue(variadic)
        self.assertEqual(metrics.signature("void f(void) {}")[1], [])

    def test_casts(self):
        self.assertEqual(metrics.count_casts("x = (int)y + (char *)p; if (a) (b);"), 2)

    def test_scorecard(self):
        gt_int = {"ptr": 0, "base": "int", "kind": "primitive", "size": 4, "unsigned": False}
        fn = {"entry": 0x10, "params": [{"index": 0, "type": gt_int}], "variadic": False,
              "return": gt_int, "locals": [], "calls": [], "lines": [0x10, 0x14],
              "noreturn": False, "facts": {"cfg": cfg.build("{ return a; }")}}
        rec = {"code": "int sub_10(int a0)\n{\n  return a0;\n}\n", "error": None,
               "warnings": [], "variables": [{"name": "a0", "type": "int", "kind": "arg", "arg_index": 0}],
               "line_mappings": [{"line_number": 3, "addresses": [0x10, 0x14]}]}
        card = metrics.score(fn, rec, {"shift": 0})
        self.assertEqual(card["proto_exact"], 1.0)
        self.assertEqual(card["cfg_ged"], 0.0)
        self.assertEqual(card["addr_coverage"], 1.0)
        self.assertEqual(metrics.score(fn, None, {}), {"found": 0.0})

    def test_output_sanity_counters(self):
        code = ("int f(void)\n{\n  long v3; // temp\n  long v_12; // temp\n"
                "  *(_QWORD *)(0LL) = 1;\n  *(_DWORD *)0x10 = 2;\n"
                "  x = *(_QWORD *)(rsp + 0x8);\n  return result;\n}\n")
        card = metrics.source_free({"code": code})
        self.assertEqual(card["null_deref_sites"], 1.0)
        self.assertEqual(card["impossible_lvalue_sites"], 1.0)
        self.assertEqual(card["lost_frame_offset_sites"], 1.0)
        self.assertEqual(card["leaked_temp_decls"], 2.0)
        self.assertEqual(card["stale_return_result"], 1.0)
        clean = "int f(void)\n{\n  int result;\n  result = 0;\n  return result;\n}\n"
        card = metrics.source_free({"code": clean})
        self.assertEqual(card["stale_return_result"], 0.0)
        self.assertEqual(card["leaked_temp_decls"], 0.0)

    def test_binary_source_free_sums_the_counters(self):
        dirty = {"code": "int f(void)\n{\n  long v3; // temp\n  *(_QWORD *)(0LL) = 1;\n  return result;\n}\n"}
        clean = {"code": "int g(void)\n{\n  int result;\n  result = 0;\n  return result;\n}\n"}
        totals = metrics.binary_source_free({"functions": [dirty, clean]})
        self.assertEqual(totals["null_deref_sites"], 1.0)
        self.assertEqual(totals["leaked_temp_decls"], 1.0)
        self.assertEqual(totals["stale_return_result"], 1.0)
        self.assertEqual(totals["impossible_lvalue_sites"], 0.0)
        self.assertEqual(metrics.binary_source_free({}), {k: 0.0 for k in metrics.SOURCE_FREE_COUNTS})

    def test_every_metric_has_a_direction_entry(self):
        for name, (hib, text) in metrics.METRICS.items():
            self.assertIn(hib, (True, False, None), name)
            self.assertTrue(text, name)


class TextMetricTests(unittest.TestCase):
    def test_flags_carriers_temps_and_stack_derefs(self):
        body = r"""int f(__int64 a1) {
    __int64 v16; // temp
    __int64 c4; // rsp
    __int64 c3 = a1; // rbx
    _BOOL c12 = !c3; // ZF
    char c10 = 0; // CF
    *(_BYTE *)(c4 + 8) = 0;
    *(_QWORD *)(rbp - 0x10) = v16;
    if (c12) {
    } else {
        goto label_1;
    }
label_1:;
    return c3;
}
"""
        m = textmetrics.measure(body)
        self.assertEqual(m["flag_vars"], 2)
        self.assertEqual(m["leaked_temps"], 1)
        self.assertEqual(m["register_carriers"], 2)
        self.assertEqual(m["raw_stack_accesses"], 2)
        self.assertEqual(m["empty_blocks"], 1)
        self.assertEqual(m["dead_stores"], 1, "c10 is written and never read")

    def test_aarch64_nzcv_pack_and_overflow_idioms(self):
        body = r"""void g(void * a1) {
    __int64 c2 = 5; // r9
    _BOOL c8 = c2 == 3LL; // reg?
    char v20 = LOBYTE(c2 < 2LL); // temp
    _BOOL c9 = (_QWORD)2LL <= (_QWORD)c2; // reg?
    _BOOL c10 = __OFSUB__(c2, 2LL); // reg?
    int c11 = ((_DWORD)(v20) << 0x1f) | ((_DWORD)(c8) << 0x1e) | ((_DWORD)(c9) << 0x1d) | ((_DWORD)(c10) << 0x1c); // reg?
}
"""
        m = textmetrics.measure(body)
        self.assertEqual(m["flag_vars"], 5)
        self.assertEqual(m["dead_stores"], 1, "only the NZCV word is never read")

    def test_compound_assignments_and_stores_through_pointers_are_reads(self):
        body = r"""int h(struct s * a1) {
    int n = 0;
    n += 2;
    a1->x = n;
    *a1 = 0;
    return 0;
}
"""
        self.assertEqual(textmetrics.measure(body)["dead_stores"], 0)

    def test_ghidra_engine_flags_and_register_inputs(self):
        body = r"""int f(int a1) {
  char in_CF;
  long in_RAX;
  bool v1;
  v1 = SCARRY4(a1, 1);
  if (v1 != in_CF) {
    return (int)in_RAX;
  }
  return 0;
}
"""
        m = textmetrics.measure(body)
        self.assertEqual(m["flag_vars"], 2)
        self.assertEqual(m["register_carriers"], 1)


class PairTests(unittest.TestCase):
    def test_linked_image_shift_is_calibrated(self):
        gt = {"relocatable": False, "functions": {
            "0x1000": {"entry": 0x1000, "key": "0x1000"}, "0x1100": {"entry": 0x1100, "key": "0x1100"}}}
        doc = {"functions": [{"address": 0x101000, "name": "a"}, {"address": 0x101100, "name": "b"}]}
        paired, shift, _ = runner.pair(gt, doc)
        self.assertEqual(shift, 0x100000)
        self.assertEqual(len(paired), 2)

    def test_object_pairs_by_section_offset(self):
        gt = {"relocatable": True, "functions": {
            "0x40": {"entry": 0x40, "key": ".text+0x40"}}}
        doc = {"functions": [{"address": 0x100040, "name": "f",
                              "object_location": {"section": ".text", "offset": 0x40}}]}
        paired, shift, _ = runner.pair(gt, doc)
        self.assertEqual(list(paired), ["0x40"])
        self.assertEqual(shift, 0x100000)


class ReportTests(unittest.TestCase):
    def test_compare_counts_direction(self):
        con = sqlite3.connect(":memory:")
        con.executescript(db.SCHEMA)
        con.executemany("INSERT INTO metrics VALUES(?,?,?)",
                        [("cfg_ged", 0, ""), ("proto_exact", 1, "")])
        bid = db.upsert_binary(con, {"id": "u/c/b"})
        f1 = db.upsert_function(con, bid, "0x1", "f1", 1, 10, {})
        f2 = db.upsert_function(con, bid, "0x2", "f2", 2, 10, {})
        a = db.new_run(con, label="x=off", tool="unlace")
        b = db.new_run(con, label="x=on", tool="unlace")
        con.executemany("INSERT INTO results VALUES(?,?,?,?)", [
            (a, f1, "cfg_ged", 4), (b, f1, "cfg_ged", 1),
            (a, f2, "cfg_ged", 0), (b, f2, "cfg_ged", 2),
            (a, f1, "proto_exact", 0), (b, f1, "proto_exact", 1)])
        out = report.compare(con, "x=off", "x=on")
        ged = out["metrics"]["cfg_ged"]
        self.assertEqual((ged["improved"], ged["worse"]), (1, 1))
        self.assertEqual(ged["regressions"][0]["function"], "f2")
        self.assertEqual(out["metrics"]["proto_exact"]["improved"], 1)
        self.assertEqual(report.worst(con, b, "cfg_ged")["functions"][0]["function"], "f2")


class NoreturnClaimTest(unittest.TestCase):
    """noreturn_agree reads the function's own verdict, not its call sites."""

    ENTRY = 0x1C940

    def _rec(self, warnings, code="void f(void)\n{\n  abort(); // no-return\n}"):
        return {"address": self.ENTRY, "code": code, "warnings": warnings}

    def test_call_site_warning_is_not_the_functions_verdict(self):
        # A caller of abort whose own body returns: the warning sits on a call line.
        rec = self._rec([{"kind": "no-return", "message": "Subroutine does not return",
                          "line": 6, "address": 0x519C}], code="int g(void)\n{\n  abort();\n}")
        self.assertFalse(metrics._noreturn_claim(rec))

    def test_header_warning_at_entry_is_the_verdict(self):
        rec = self._rec([{"kind": "no-return", "message": "Subroutine does not return",
                          "line": 1, "address": self.ENTRY}])
        self.assertTrue(metrics._noreturn_claim(rec))

    def test_header_warning_at_another_address_is_not(self):
        rec = self._rec([{"kind": "no-return", "message": "Subroutine does not return",
                          "line": 1, "address": self.ENTRY + 4}], code="int g(void)\n{\n}")
        self.assertFalse(metrics._noreturn_claim(rec))


class RecompilesTests(unittest.TestCase):
    def test_no_clang_scores_nothing_rather_than_everything(self):
        from unittest import mock
        decompiled = mock.Mock(returncode=0, stdout="// Function: f @ 0x10\nint f(void) { return g; }\n")
        with mock.patch.object(runner.shutil, "which", return_value=None), \
                mock.patch.object(runner.subprocess, "run", return_value=decompiled):
            self.assertEqual(runner.project_scores("unlace", "bin", [], [], 10, 10), {})


class DecompileAllTests(unittest.TestCase):
    def test_a_nonzero_exit_is_an_error_even_with_json(self):
        from unittest import mock
        failed = mock.Mock(returncode=1, stdout='{"count": 0, "error": "no functions", "functions": []}',
                           stderr="")
        with mock.patch.object(runner.subprocess, "run", return_value=failed):
            doc, err, _ = runner.decompile_all("unlace", "bin", [], [], 10, 10)
        self.assertIsNone(doc)
        self.assertIn("no functions", err)


class ByOptionTests(unittest.TestCase):
    def test_an_unfinished_run_is_left_out(self):
        con = sqlite3.connect(":memory:")
        con.executescript(db.SCHEMA)
        bid = db.upsert_binary(con, {"id": "u/c/b"})
        fid = db.upsert_function(con, bid, "0x1", "f", 1, 10, {})
        done = db.new_run(con, label="done", tool="unlace")
        partial = db.new_run(con, label="partial", tool="unlace")
        con.execute("UPDATE runs SET finished='now' WHERE id=?", (done,))
        con.executemany("INSERT INTO results VALUES(?,?,?,?)",
                        [(done, fid, "cfg_ged", 1), (partial, fid, "cfg_ged", 5)])
        self.assertEqual([r["label"] for r in report.by_option(con, "cfg_ged")["runs"]], ["done"])


class FunctionPointerDepthTests(unittest.TestCase):
    def test_a_pointer_to_a_function_pointer_keeps_both_hops(self):
        from types import SimpleNamespace
        from unittest import mock
        from scripts.quality import dwarf
        sub = SimpleNamespace(tag="DW_TAG_subroutine_type")
        with mock.patch.object(dwarf.ss, "_resolve", return_value=(sub, 2)):
            spelling = dwarf._resolved_spelling(None)
        self.assertEqual(typeshape.parse_type(spelling)["ptr"], 2)


class CorpusCellTests(unittest.TestCase):
    def _cell(self, **extra):
        return {"unit": "u", "compiler": "gcc", "opt": "O2", "arch": "x86_64", "binaries": [], **extra}

    def test_a_skipped_retry_keeps_the_earlier_build(self):
        from scripts.quality import corpus
        built = self._cell(binaries=[{"id": "u/b"}])
        retry = self._cell(skipped="compile failed")
        self.assertEqual(corpus.merge_cells([built], [retry]), [{**built, "stale": "compile failed"}])
        self.assertEqual(corpus.merge_cells([retry], [built]), [built])
        self.assertEqual(corpus.merge_cells([{**built, "stale": "compile failed"}], [built]), [built])
        self.assertEqual(corpus.merge_cells([], [retry]), [retry])

    def test_a_cell_whose_every_strip_fails_is_skipped(self):
        import tempfile
        from pathlib import Path
        from unittest import mock
        from scripts.quality import corpus
        unit = corpus.Unit("u", "program", [Path("u.c")], [], [], "exe", {})
        cell = corpus.Cell(unit, "gcc", "O2", "x86_64")
        manifest = {"arch": {"x86_64": {"link": True, "host": True}}, "matrix": {}}

        def run(cmd, *args, **kwargs):
            return mock.Mock(returncode=1 if cmd[0] == "strip" else 0, stderr="strip: bad")

        with tempfile.TemporaryDirectory() as out, \
                mock.patch.object(corpus, "driver", return_value=["cc"]), \
                mock.patch.object(corpus, "strip_tool", return_value="strip"), \
                mock.patch.object(corpus, "_run", side_effect=run):
            record = corpus.build_cell(cell, manifest, Path(out), False, None)
        self.assertEqual(record["skipped"], "strip failed")
        self.assertEqual(record["binaries"], [])

    def test_a_failed_strip_leaves_the_previous_stripped_twin(self):
        import tempfile
        from pathlib import Path
        from unittest import mock
        from scripts.quality import corpus
        unit = corpus.Unit("u", "program", [Path("u.c")], [], [], "exe", {})
        cell = corpus.Cell(unit, "gcc", "O2", "x86_64")
        manifest = {"arch": {"x86_64": {"link": True, "host": True}}, "matrix": {}}

        def run(cmd, *args, **kwargs):
            if cmd[0] == "strip":
                # GNU strip deletes its -o file when it fails part-way.
                Path(cmd[cmd.index("-o") + 1]).unlink(missing_ok=True)
                return mock.Mock(returncode=1, stderr="strip: File size limit exceeded")
            return mock.Mock(returncode=0, stderr="")

        with tempfile.TemporaryDirectory() as out:
            twin = Path(out) / "u" / cell.tag / "u.stripped"
            twin.parent.mkdir(parents=True)
            twin.write_bytes(b"previous build")
            with mock.patch.object(corpus, "driver", return_value=["cc"]), \
                    mock.patch.object(corpus, "strip_tool", return_value="strip"), \
                    mock.patch.object(corpus, "_run", side_effect=run):
                corpus.build_cell(cell, manifest, Path(out), False, None)
            self.assertEqual(twin.read_bytes(), b"previous build")

    def test_one_failed_strip_of_several_replaces_no_twin(self):
        import tempfile
        from pathlib import Path
        from unittest import mock
        from scripts.quality import corpus
        unit = corpus.Unit("u", "program", [Path("a.c"), Path("b.c")], [], [], "exe", {})
        cell = corpus.Cell(unit, "gcc", "O2", "x86_64")
        manifest = {"arch": {"x86_64": {"link": False, "host": True}}, "matrix": {}}

        def run(cmd, *args, **kwargs):
            if cmd[0] == "strip":
                out = Path(cmd[cmd.index("-o") + 1])
                if "a.o" in cmd[-1]:
                    out.write_bytes(b"new a")
                    return mock.Mock(returncode=0, stderr="")
                return mock.Mock(returncode=1, stderr="strip: bad b")
            return mock.Mock(returncode=0, stderr="")

        with tempfile.TemporaryDirectory() as out:
            obj = Path(out) / "u" / cell.tag / "obj"
            obj.mkdir(parents=True)
            (obj / "a.o.stripped").write_bytes(b"old a")
            with mock.patch.object(corpus, "driver", return_value=["cc"]), \
                    mock.patch.object(corpus, "strip_tool", return_value="strip"), \
                    mock.patch.object(corpus, "_run", side_effect=run):
                record = corpus.build_cell(cell, manifest, Path(out), False, None)
            self.assertEqual(record["skipped"], "strip failed")
            self.assertEqual(record["binaries"], [])
            self.assertEqual((obj / "a.o.stripped").read_bytes(), b"old a")
            self.assertEqual(list(obj.glob("*.tmp")), [])


if __name__ == "__main__":
    unittest.main()
