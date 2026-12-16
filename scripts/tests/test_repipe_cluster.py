import unittest

from scripts.repipe import cluster


class LegacySubcommandTests(unittest.TestCase):
    def test_a_removed_command_keeps_its_identity_and_track(self):
        probe = {"cmd": ["unlace", "decompile-project", "./a.out", "-o", "out"]}
        self.assertEqual(cluster._subcommand(probe), "decompile-project")
        self.assertEqual(cluster.TRACK_BY_SUBCOMMAND[cluster._subcommand(probe)], "quality")


if __name__ == "__main__":
    unittest.main()
