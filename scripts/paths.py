"""Locate the unlace repo root and its built artifacts.

Run the tooling from the repo root (``python -m scripts.<mod>``) so the ``scripts``
package is importable; the repo root is the parent of this package directory.
Environment overrides are honored so the tooling can point at an out-of-tree build.
"""
import os
from pathlib import Path


def repo_root() -> Path:
    """Return the unlace repository root (override with UNLACE_ROOT)."""
    env = os.environ.get("UNLACE_ROOT")
    if env:
        return Path(env).resolve()
    return Path(__file__).resolve().parents[1]


def specs_dir() -> Path:
    """Root passed as -sleighpath / SLEIGHHOME (contains Ghidra/Processors/...)."""
    env = os.environ.get("UNLACE_SPECS")
    if env:
        return Path(env).resolve()
    return repo_root() / "specs"


def datatests_dir() -> Path:
    return repo_root() / "tests" / "datatests"


def stage_datatests_dir() -> Path:
    """unlace-owned stage-model issue testcases (see tests/stages/README.md)."""
    return repo_root() / "tests" / "stages"


def binary(name: str, env_var: str = None) -> Path:
    """Resolve a built engine binary, honoring a per-binary env override.

    An explicit ``$<env_var>`` override (e.g. ``UNLACE_DECOMP_DBG``) always wins;
    otherwise the binary is the Rust build at ``target/$UNLACE_RUST_PROFILE/<name>``,
    or with no profile set the dev build (``target/debug``), falling back to
    ``target/release`` when only that one exists. The SLEIGH
    compiler binary is named ``slacomp`` (the decompiler binaries keep the
    upstream names ``decomp_dbg`` / ``decomp_test_dbg``).
    """
    if env_var:
        override = os.environ.get(env_var)
        if override:
            return Path(override).resolve()
    exe = "slacomp" if name == "sleigh_opt" else name
    target = repo_root() / "target"
    profile = os.environ.get("UNLACE_RUST_PROFILE")
    if profile:
        return target / profile / exe
    debug = target / "debug" / exe
    release = target / "release" / exe
    return release if not debug.exists() and release.exists() else debug


def unlace() -> Path:
    return binary("unlace", "UNLACE_BIN")


def decomp_dbg() -> Path:
    return binary("decomp_dbg", "UNLACE_DECOMP_DBG")


def sleigh() -> Path:
    return binary("sleigh_opt", "UNLACE_SLEIGH")
