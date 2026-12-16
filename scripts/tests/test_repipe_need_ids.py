"""A need record's probe and acceptance ids are derived from cmd + expect (probe.py), so
the front matter, the fenced probe and docs/re-needs/index.json must name the derived id;
verify refuses a fenced probe whose id does not match before it runs it."""
import json
import re
import unittest
from pathlib import Path

from scripts.repipe import verify

REPO = Path(__file__).resolve().parents[2]
NEEDS = REPO / "docs" / "re-needs"
ARMS = (("Acceptance", True, "acceptance_id"), ("Reproduction", False, "probe_id"))


def front_matter(text, key):
    m = re.search(r"^%s:[ \t]*(\S+)[ \t]*$" % key, text, re.M)
    return None if not m or m.group(1) == "null" else m.group(1)


class NeedIdTests(unittest.TestCase):
    def test_record_ids_match_the_derived_ids(self):
        stale = []
        for path in sorted(NEEDS.glob("*.md")):
            text = path.read_text()
            for section, is_acceptance, key in ARMS:
                probe, _raw = verify._fenced_probe(verify._section(text, section))
                if not probe:
                    continue
                derived = verify._probe_id(probe, is_acceptance)
                for where, named in (("fenced", probe.get("probe_id")),
                                     ("front matter", front_matter(text, key))):
                    if named and named != derived:
                        stale.append("%s %s %s %s != %s" % (path.name, section, where, named, derived))
        self.assertEqual(stale, [], "\n".join(stale))

    def test_index_names_the_records_ids(self):
        index = json.loads((NEEDS / "index.json").read_text())
        stale = []
        for row in index["needs"]:
            record = NEEDS / ("%s.md" % row["need_id"])
            if not record.is_file():
                continue
            text = record.read_text()
            for _section, _acc, key in ARMS:
                if row.get(key) != front_matter(text, key):
                    stale.append("%s %s %s != %s" % (row["need_id"], key, row.get(key),
                                                     front_matter(text, key)))
        self.assertEqual(stale, [], "\n".join(stale))


if __name__ == "__main__":
    unittest.main()
