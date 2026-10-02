#!/bin/bash
# One-shot backend validation: format, lint, and refresh the offline SQLx cache.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Steps (in order):
#   1. cargo fmt (per-crate rustfmt.toml, 120-width)
#   2. cargo clippy --all-targets
#   3. ./sqlx-prepare.sh (refreshes backend/.sqlx/; requires the live dev DB in ./data)
#
# Usage: ./backend/validate.sh

set -euo pipefail

# Resolve the script's own directory so this works no matter where it's invoked from.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cd "$SCRIPT_DIR"

cargo fmt
cargo clippy --all-targets
./sqlx-prepare.sh
