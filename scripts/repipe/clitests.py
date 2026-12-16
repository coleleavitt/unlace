"""``python -m scripts.repipe.clitests``: the module path theseus/harness/target.ts runs.

The runner is ``scripts.clitests``; this forwards to it so theseus keeps working unchanged.
The binary theseus names in ``$REPIPE_UNLACE`` wins over an ambient ``$UNLACE_BIN``.
"""
import os
import sys

from scripts.clitests.run import main


def forward(argv=None):
    if os.environ.get("REPIPE_UNLACE"):
        os.environ["UNLACE_BIN"] = os.environ["REPIPE_UNLACE"]
    return main(argv)


if __name__ == "__main__":
    sys.exit(forward())
