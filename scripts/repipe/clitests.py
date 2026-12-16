"""``python -m scripts.repipe.clitests``: the module path theseus/harness/target.ts runs.

The runner is ``scripts.clitests``; this forwards to it so theseus keeps working unchanged.
"""
import sys

from scripts.clitests.run import main

if __name__ == "__main__":
    sys.exit(main())
