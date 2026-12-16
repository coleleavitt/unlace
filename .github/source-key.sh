#!/usr/bin/env bash
# Content keys of the release build of the checkout at $1 (default: .), as GITHUB_OUTPUT lines.
# `code` covers every input cargo reads; `docs` the docs the binary embeds (unlace-cli's
# src/docs.rs), which change `unlace docs` but no decompilation. Both are git object ids, so two
# commits with the same inputs share a key whatever their history, and a base worktree outside
# the workspace (where hashFiles cannot reach) is keyed the same way.
set -euo pipefail
dir=${1:-.}

ids() {
  local p
  for p in "$@"; do
    printf '%s %s\n' "$p" "$(git -C "$dir" rev-parse -q --verify "HEAD:$p" || echo -)"
  done | sha256sum | cut -c1-32
}

echo "code=$(ids crates specs Cargo.toml Cargo.lock .config .github/workflows/build-release.yml)"
echo "docs=$(ids docs/cli.md docs/options.md docs/phases.md docs/modes.md)"
