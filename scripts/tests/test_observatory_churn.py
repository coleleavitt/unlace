import json
import re
import shutil
import subprocess
import unittest
from datetime import datetime, timezone
from pathlib import Path

from scripts.observatory import churn


def commit(date, author="Ada", agent=False, files=()):
    return {"sha": "0" * 40, "date": date, "author": author, "agent": agent, "files": list(files)}


class ClassifyTests(unittest.TestCase):
    def test_buckets(self):
        tags = churn._classify("crates/unlace-middle/src/p3_dataflow/heritage.rs")
        self.assertEqual(tags, {"area": "crates", "crate": "unlace-middle", "phase": "P3"})
        tags = churn._classify("crates/unlace-middle/src/substrate/op.rs")
        self.assertEqual(tags["phase"], "substrate")
        self.assertEqual(churn._classify("docs/spec/05-types.md")["crate"], None)
        self.assertIsNone(churn._classify("specs/Ghidra/Processors/x86/foo.sinc"))
        self.assertIsNone(churn._classify("go.pid"))


PAGES = Path(__file__).resolve().parents[1] / "observatory" / "pages"


@unittest.skipUnless(shutil.which("node"), "needs node")
class GroupKeyTests(unittest.TestCase):
    def group(self, path):
        page = (PAGES / "churn.html").read_text(encoding="utf-8")
        fn = re.search(r"^function groupKey\(.*?^}$", page, re.S | re.M).group(0)
        file = dict(churn._classify(path), path=path)
        script = "%s\nprocess.stdout.write(groupKey(%s, 'crates'));" % (fn, json.dumps(file))
        return subprocess.run(["node", "-e", script], capture_output=True, text=True,
                              check=True).stdout

    def test_every_phase_crate_groups_by_phase(self):
        self.assertEqual(self.group("crates/unlace-bandb/src/p4_calls/callbacktype.rs"),
                         "unlace-bandb / P4")
        self.assertEqual(self.group("crates/unlace-middle/src/substrate/op.rs"),
                         "unlace-middle / substrate")
        self.assertEqual(self.group("crates/unlace-decomp/src/lib.rs"), "unlace-decomp / (crate root)")
        self.assertEqual(self.group("crates/unlace-cli/src/main.rs"), "unlace-cli")


class AggregateTests(unittest.TestCase):
    NOW = datetime(2026, 10, 17, tzinfo=timezone.utc)

    def test_windows_authors_and_tracking(self):
        commits = [
            commit("2026-10-10", agent=True, files=[("docs/a.md", 5, 1)]),
            commit("2026-08-01", author="Bo", files=[("docs/a.md", 7, 2)]),
            commit("2025-01-01", files=[("docs/a.md", 100, 0), ("docs/gone.md", 9, 9)]),
        ]
        rows = churn.aggregate(commits, {"docs/a.md"}, self.NOW)
        self.assertEqual([row["path"] for row in rows], ["docs/a.md"])
        row = rows[0]
        self.assertEqual(row["windows"]["d30"], {"added": 5, "removed": 1, "commits": 1, "agentCommits": 1})
        self.assertEqual(row["windows"]["d90"]["commits"], 2)
        self.assertEqual(row["windows"]["d365"]["commits"], 2)
        self.assertEqual(row["windows"]["all"], {"added": 112, "removed": 3, "commits": 3, "agentCommits": 1})
        self.assertEqual(row["last"], "2026-10-10")
        self.assertEqual(row["authors"][0], {"name": "Ada", "commits": 2})

    def test_window_boundary_inclusive(self):
        boundary = "2026-09-17"  # exactly 30 days before NOW
        rows = churn.aggregate([commit(boundary, files=[("docs/a.md", 1, 0)])], {"docs/a.md"}, self.NOW)
        self.assertEqual(rows[0]["windows"]["d30"]["commits"], 1)


if __name__ == "__main__":
    unittest.main()
