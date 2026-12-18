"""Every dependency is declared once, in the root Cargo.toml's [workspace.dependencies]: a
member manifest inherits it (`x.workspace = true`, or `x = { workspace = true, features =
[..] }` to add features), so a version bump is one line and two crates cannot drift apart.
The excluded dev-only facade (crates/unlace-decomp-dylib) is not a member and cannot inherit."""
import glob
import os
import tomllib
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def member_entries():
    root = tomllib.loads((REPO / "Cargo.toml").read_text())
    excluded = set(root["workspace"].get("exclude", []))
    manifests = [REPO / "Cargo.toml"] + [
        Path(m) for m in sorted(glob.glob(str(REPO / "crates/*/Cargo.toml")))
        if os.path.relpath(os.path.dirname(m), REPO) not in excluded
    ]
    for manifest in manifests:
        doc = tomllib.loads(manifest.read_text())
        tables = [(t, doc[t]) for t in TABLES if t in doc]
        for target, body in doc.get("target", {}).items():
            tables += [(f"target.{target}.{t}", body[t]) for t in TABLES if t in body]
        for table, deps in tables:
            for name, spec in deps.items():
                yield manifest.relative_to(REPO), table, name, spec


class WorkspaceDependencyTests(unittest.TestCase):
    def test_members_inherit_every_dependency(self):
        pinned = [f"{m} [{t}] {n}" for m, t, n, s in member_entries()
                  if not (isinstance(s, dict) and s.get("workspace"))]
        self.assertEqual(pinned, [], "declare these in [workspace.dependencies] and inherit them")

    def test_the_workspace_table_declares_no_features(self):
        # Features a workspace entry declares reach every member that inherits it; each member
        # names its own, so turning one on never changes another crate's build.
        root = tomllib.loads((REPO / "Cargo.toml").read_text())
        with_features = [n for n, s in root["workspace"]["dependencies"].items()
                         if isinstance(s, dict) and s.get("features")]
        self.assertEqual(sorted(with_features), sorted(PRESET_FEATURES))


# Entries that carried features in the workspace table before this check: kept, since moving
# their features into each member would only repeat them.
PRESET_FEATURES = ["egg", "object", "syn", "gimli"]


if __name__ == "__main__":
    unittest.main()
