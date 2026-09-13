#!/bin/bash
# cargo-sqlx wrapper: runs `cargo sqlx prepare -- --all-targets` in the backend
# directory without requiring the caller to cd.
#
# cargo-sqlx requires a Cargo.toml in the current working directory and has no
# --manifest-path equivalent, so the cd happens here, inside the script.
#
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Requires a live database (see backend/.env) for compile-time SQL verification.
# Always uses -- --all-targets so test-target queries are not pruned from .sqlx/.
#
# Usage: ./backend/sqlx-prepare.sh

set -euo pipefail

# Resolve the script's own directory so this works no matter where it's invoked from.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cd "$SCRIPT_DIR"
exec cargo sqlx prepare -- --all-targets
