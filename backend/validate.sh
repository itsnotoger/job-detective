#!/bin/bash

set -euo pipefail

# cargo sqlx has no --manifest-path, so this cd is load-bearing.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

cd "$SCRIPT_DIR"

# Same function as tests/run_integration_tests.sh — keep in sync.
kill_backend() {
    if command -v taskkill > /dev/null 2>&1; then
        taskkill //IM job_detective_backend.exe //F > /dev/null 2>&1 || true
        return
    fi
    if command -v pgrep > /dev/null 2>&1; then
        pgrep -f "job_detective_backend" | xargs kill 2>/dev/null || true
        return
    fi
    if command -v pkill > /dev/null 2>&1; then
        pkill -f "job_detective_backend" || true
    fi
}

kill_backend

cargo fmt
cargo clippy --all-targets -- -D warnings
cargo sqlx prepare -- --all-targets
cargo test --bins -- --quiet
