import json
import os
import shutil
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from scripts import paths
from scripts.clitests import probe, run


class ClitestsRunnerTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cmp"), "cmp is on the default allowlist")
    def test_allowlisted_tool_may_run(self):
        self.assertIsNone(probe.check_executable(["cmp"]))

    def test_interpreter_is_refused(self):
        self.assertIn("runs code passed as an argument", probe.check_executable(["bash", "-c", "true"]))

    def test_unlisted_executable_is_refused(self):
        with tempfile.TemporaryDirectory() as d:
            fake = os.path.join(d, "unlace")
            with open(fake, "w") as fh:
                fh.write("#!/bin/sh\n")
            os.chmod(fake, 0o755)
            with mock.patch.dict(os.environ, {"UNLACE_BIN": "/nonexistent"}):
                self.assertIn("not one of the allowed", probe.check_executable([fake]))

    def test_vendorable_needs_an_in_repo_target(self):
        self.assertEqual(run.vendorable({"cmd": ["{{UNLACE}}", "--help"]})[0], True)
        self.assertEqual(run.vendorable({"cmd": ["{{BIN}}"]})[0], False)
        dataset = {"target": {"binary_source": "dataset"}}
        self.assertEqual(run.vendorable(dataset)[0], False)

    def test_every_case_is_vendorable(self):
        for path in run.cases():
            with self.subTest(case=os.path.basename(path)):
                with open(path) as fh:
                    ok, why = run.vendorable(json.load(fh))
                self.assertTrue(ok, why)

    def test_theseus_binary_wins_over_ambient_unlace_bin(self):
        from scripts.repipe import clitests
        seen = {}
        env = {"UNLACE_BIN": "/ambient/unlace", "REPIPE_UNLACE": "/theseus/unlace"}
        with mock.patch.dict(os.environ, env), \
                mock.patch.object(clitests, "main", lambda argv: seen.setdefault("bin", paths.unlace())):
            clitests.forward([])
        self.assertEqual(seen["bin"], Path("/theseus/unlace"))

    def test_relative_unlace_bin_is_resolved(self):
        with mock.patch.dict(os.environ, {"UNLACE_BIN": "target/x/unlace"}):
            self.assertTrue(paths.unlace().is_absolute())

    def test_no_matching_case_fails(self):
        self.assertEqual(run.main(["--name", "no-such-case"]), 1)
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(run.main(["--dir", d]), 1)


if __name__ == "__main__":
    unittest.main()
