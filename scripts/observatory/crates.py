"""Workspace crate inventory (cargo metadata --no-deps) plus line counts for
tracked Rust sources, per crate and per phase folder/module. A phase folder
(`pN_*`, `substrate`, `infra`) is counted across every crate that has one: since
the crate split a phase's IR half and its passes sit in different crates."""
import json
import re
import subprocess
from pathlib import Path

from scripts.paths import repo_root

PHASE_FOLDER = re.compile(r"^(p[0-9]_[a-z0-9_]+|substrate|infra)$")


def _tracked_rs(root: Path) -> list:
    out = subprocess.run(
        ["git", "ls-files", "crates/*.rs", "crates/**/*.rs"],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    return [line for line in out.stdout.splitlines() if line.endswith(".rs")]


def _line_count(path: Path) -> int:
    return path.read_text(encoding="utf-8", errors="replace").count("\n")


def collect(root: Path | None = None) -> dict:
    """Return {"crates": [...], "folders": {folder: {files, loc, modules[]}}}."""
    root = root or repo_root()
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1"],
            cwd=root,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
    )

    counts: dict = {}
    folders: dict = {}
    for rel in _tracked_rs(root):
        parts = rel.split("/")
        crate = parts[1]
        loc = _line_count(root / rel)
        stat = counts.setdefault(crate, {"files": 0, "loc": 0})
        stat["files"] += 1
        stat["loc"] += loc
        if len(parts) > 4 and parts[2] == "src" and PHASE_FOLDER.match(parts[3]):
            folder = folders.setdefault(parts[3], {"files": 0, "loc": 0, "modules": []})
            folder["files"] += 1
            folder["loc"] += loc
            folder["modules"].append(
                {
                    "crate": crate,
                    "file": "/".join(parts[4:]),
                    "loc": loc,
                    "native": parts[-1].startswith("unlace_"),
                }
            )
    for folder in folders.values():
        folder["modules"].sort(key=lambda module: (-module["loc"], module["crate"], module["file"]))

    crates = []
    for package in sorted(meta["packages"], key=lambda item: item["name"]):
        path = Path(package["manifest_path"]).parent
        stat = counts.get(path.name, {"files": 0, "loc": 0})
        crates.append(
            {
                "name": package["name"],
                "path": str(path.relative_to(root)),
                "description": package.get("description") or "",
                "files": stat["files"],
                "loc": stat["loc"],
                "deps": sorted(
                    dep["name"] for dep in package["dependencies"] if dep["name"].startswith("unlace-")
                ),
            }
        )
    return {"crates": crates, "folders": folders}
