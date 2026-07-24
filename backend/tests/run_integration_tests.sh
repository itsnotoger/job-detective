#!/bin/bash
# Full integration test cycle: kill backend, start with mock, test, kill.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Usage (from repo root):
#   ./backend/tests/run_integration_tests.sh                 # run all tests
#   ./backend/tests/run_integration_tests.sh test_name       # run a single test
#   ./backend/tests/run_integration_tests.sh --list          # list all tests

set -euo pipefail

# Resolve the script's directory so we can find backend/.env and backend/Cargo.toml
# regardless of where the script is invoked from.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

# ── Kill any running backend (cross-platform) ─────────────────────────────────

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

# ── Wait for backend to be ready ──────────────────────────────────────────────

# Parse a KEY=VALUE line from .env (handles quotes, strips comments).
parse_env() {
    local file="$1" key="$2" val
    if [ -f "$file" ]; then
        val=$(grep "^${key}=" "$file" 2>/dev/null | head -1 | sed "s/^${key}=//" | sed "s/^[\"']//;s/[\"']$//" | sed "s/#.*//" | tr -d '[:space:]')
        echo "$val"
    fi
}

wait_for_backend() {
    # Derive port from backend/.env; fall back to 3000 (standard convention).
    local port
    port="$(parse_env "$BACKEND_DIR/.env" BACKEND_PORT)"
    port="${port:-3000}"
    for i in $(seq 1 30); do
        if curl -sf "http://localhost:${port}/" > /dev/null 2>&1; then
            return 0
        fi
        sleep 1
    done
    echo "ERROR: backend did not become ready within 30s" >&2
    return 1
}

# ── Main ──────────────────────────────────────────────────────────────────────

echo "=== Integration Test Cycle ==="

# 0. Ensure the database exists.
# The backend's .env sets DATABASE_URL=sqlite:../data/job_detective.db
# (relative to backend/), which resolves to the project root.
# The provisioner (setup.sh) creates and migrates this DB — it must
# be run at least once before integration tests can compile the backend.
PROJECT_ROOT="$(cd "$BACKEND_DIR/.." && pwd)"
DB_FILE="$PROJECT_ROOT/data/job_detective.db"
if [ ! -f "$DB_FILE" ]; then
    echo "ERROR: database not found at ${DB_FILE}" >&2
    echo "Run ./setup.sh first to provision the database." >&2
    exit 1
fi

# 1. Kill any existing backend
kill_backend

# 2. Start backend with mock provider (run from backend/ so dotenv finds .env)
# exec replaces the subshell process and fully detaches stdin/stdout/stderr
# to prevent pipeline deadlocks when tests fail on Windows/Git Bash.
export PROVIDER_TYPE=mock
export RUST_LOG=error
(cd "$BACKEND_DIR" && exec cargo run < /dev/null > /dev/null 2>&1) &
BACKEND_PID=$!

# 3. Wait for it to be ready
wait_for_backend

# 4. Run integration tests
(cd "$BACKEND_DIR" && cargo test --test integration -- "$@" --test-threads=1)
TEST_RESULT=$?

# 5. Kill the backend
kill "$BACKEND_PID" 2>/dev/null || true
kill_backend

if [ "$TEST_RESULT" -eq 0 ]; then
    echo "=== All integration tests passed ==="
else
    echo "=== Integration tests failed (exit code $TEST_RESULT) ==="
fi

# Explicitly close stdout & stderr so downstream pipes (like tail) receive EOF immediately,
# even if orphaned child handles linger on Windows.
exec 1>&-
exec 2>&-

exit "$TEST_RESULT"