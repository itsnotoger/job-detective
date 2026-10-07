#!/bin/bash
# One-shot backend validation: kill any running backend, format, lint, refresh
# the offline SQLx cache, and run unit tests.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Steps (in order):
#   1. Kill any running backend process (a running binary can block the build)
#   2. cargo fmt (per-crate rustfmt.toml, 120-width)
#   3. cargo clippy --all-targets -- -D warnings (fails on any warning)
#   4. cargo sqlx prepare -- --all-targets (refreshes backend/.sqlx/; requires the live
#      dev DB via backend/.env; -- --all-targets keeps test-target queries from being
#      pruned from the cache). Runs before the unit tests so their query! macros can
#      compile offline against a fresh cache, and so a test failure still leaves .sqlx/
#      up to date.
#   5. cargo test --bins -- --quiet (unit tests in src/; self-contained — in-memory
#      sqlite, no live DB, no running backend. --bins because this is a bin-only
#      crate: `cargo test --lib` would find no targets. --quiet is the libtest flag:
#      suppresses the per-test "... ok" lines while still printing full failure
#      details and the "test result:" summary line)
#
# Usage: ./backend/validate.sh

set -euo pipefail

# Resolve the script's own directory so this works no matter where it's invoked from.
# (cargo sqlx has no --manifest-path, so this cd is load-bearing for step 4.)
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cd "$SCRIPT_DIR"

# ── Kill any running backend (cross-platform) ─────────────────────────────────
# A running backend can block the build (the live binary holds the target
# artifacts). Same function as tests/run_integration_tests.sh.
kill_backend() {
    # Windows: taskkill //IM //F (Git Bash accepts this)
    if command -v taskkill > /dev/null 2>&1; then
        taskkill //IM job_detective_backend.exe //F > /dev/null 2>&1 || true
        return
    fi
    # Unix: pgrep + kill
    if command -v pgrep > /dev/null 2>&1; then
        pgrep -f "job_detective_backend" | xargs kill 2>/dev/null || true
        return
    fi
    # Fallback: pkill
    if command -v pkill > /dev/null 2>&1; then
        pkill -f "job_detective_backend" || true
    fi
}

kill_backend

cargo fmt
cargo clippy --all-targets -- -D warnings
cargo sqlx prepare -- --all-targets
cargo test --bins -- --quiet
