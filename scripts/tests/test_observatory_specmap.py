import unittest
from pathlib import Path

from scripts.observatory import specmap
from scripts.paths import repo_root


class SpecMapTests(unittest.TestCase):
    def test_every_decomp_folder_has_one_chapter(self):
        owners = specmap.folder_chapters()
        src = repo_root() / "crates" / "unlace-decomp" / "src"
        for entry in sorted(src.iterdir()):
            if not entry.is_dir():
                continue
            chapter = specmap.chapter_for(owners, "unlace-decomp", entry.name)
            self.assertIsNotNone(chapter, f"no owning spec chapter for {entry.name}")
            self.assertTrue((repo_root() / chapter).is_file(), chapter)

    def test_every_phase_folder_has_a_chapter_across_the_crates(self):
        owners = specmap.folder_chapters()
        for folder, want in (("p3_dataflow", "docs/spec/03-ssa-and-simplification.md"),
                             ("p7_regions", "docs/spec/07-regions.md"),
                             ("p9_emit", "docs/spec/09-emission.md"),
                             ("substrate", "docs/spec/00-overview.md")):
            self.assertEqual(specmap.phase_chapter(owners, folder), want, folder)

    def test_analysis_crate_is_owned(self):
        owners = specmap.folder_chapters()
        self.assertEqual(
            specmap.chapter_for(owners, "unlace-analysis", "loader"),
            "docs/spec/01-program-prep.md",
        )


if __name__ == "__main__":
    unittest.main()
