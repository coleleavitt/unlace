import json
import os
import shutil
import tempfile
import unittest
from unittest import mock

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

    def test_theseus_entry_point_forwards_to_the_runner(self):
        from scripts.repipe import clitests
        self.assertIs(clitests.main, run.main)


if __name__ == "__main__":
    unittest.main()
