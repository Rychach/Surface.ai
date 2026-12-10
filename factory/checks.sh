#!/usr/bin/env bash
# The repo's checks. Exit 0 only when the branch is fit to review.
#
# The gate runs this script from the main checkout with the job's worktree as
# the working directory. Keep it fast, deterministic and non-interactive: no
# watch modes, no prompts, nothing that rewrites files.
set -euo pipefail

# (cargo fmt --check is left out: main isn't rustfmt-clean, so it would fail every job.)
cargo clippy --all-targets -- -D clippy::correctness
cargo test
