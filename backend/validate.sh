#!/bin/bash
# One-shot backend validation: format, lint, and refresh the offline SQLx cache.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Steps (in order):
#   1. cargo fmt (per-crate rustfmt.toml, 120-width)
#   2. cargo clippy --all-targets -- -D warnings (fails on any warning)
#   3. cargo sqlx prepare -- --all-targets (refreshes backend/.sqlx/; requires the live
#      dev DB via backend/.env; -- --all-targets keeps test-target queries from being
#      pruned from the cache)
#
# Usage: ./backend/validate.sh

set -euo pipefail

# Resolve the script's own directory so this works no matter where it's invoked from.
# (cargo sqlx has no --manifest-path, so this cd is load-bearing for step 3.)
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cd "$SCRIPT_DIR"

cargo fmt
cargo clippy --all-targets -- -D warnings
cargo sqlx prepare -- --all-targets
