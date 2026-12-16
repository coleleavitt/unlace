"""An on|off option's runtime default is its `unlace_flag!` `shipped:` value (the
Architecture reset reads it); the catalog, docs/options.md and `unlace catalog` show the
phases.toml `default`. The two must agree, or the documented default is not the one that
runs."""
import re
import subprocess
import tomllib
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
FLAG = re.compile(
    r"unlace_flag!\(\s*(?:(?:///[^\n]*|#\[[^\n]*\])\s*)*(\w+),\s*\"([^\"]+)\",\s*\"[^\"]*\","
    r"\s*unset:\s*(\w+),\s*shipped:\s*(\w+)",
    re.S,
)
# Known disagreements, each a default flip that needs its own measurement; remove an entry
# when the flag and the catalog row are reconciled.
KNOWN = {"apihash", "varargsave"}


def catalog_defaults():
    rows = tomllib.loads((REPO / "crates/unlace-decomp/phases.toml").read_text())["settable"]
    return {row["option"]: row["default"] for row in rows if row.get("values") == "on|off"}


def shipped_flags():
    files = subprocess.run(["git", "-C", str(REPO), "grep", "-l", "unlace_flag!(", "--", "crates/*.rs"],
                           capture_output=True, text=True, check=True).stdout.split()
    flags = {}
    for name in files:
        for m in FLAG.finditer((REPO / name).read_text()):
            flags[m.group(2)] = (m.group(4) == "true", name)
    return flags


class ShippedDefaultTests(unittest.TestCase):
    def test_flag_shipped_values_match_the_catalog(self):
        defaults = catalog_defaults()
        flags = shipped_flags()
        self.assertGreater(len(flags), 100)
        wrong = sorted(
            "%s: phases.toml default %s, %s shipped %s" % (opt, defaults[opt], path, on)
            for opt, (on, path) in flags.items()
            if opt in defaults and (defaults[opt] == "on") != on and opt not in KNOWN
        )
        self.assertEqual(wrong, [], "\n".join(wrong))

    def test_known_disagreements_are_still_disagreements(self):
        defaults = catalog_defaults()
        flags = shipped_flags()
        for opt in KNOWN:
            self.assertNotEqual(defaults[opt] == "on", flags[opt][0], opt)


if __name__ == "__main__":
    unittest.main()
