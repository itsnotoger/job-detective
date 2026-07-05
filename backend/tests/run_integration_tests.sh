#!/bin/bash
# Full integration test cycle: kill backend, start with mock, test, kill.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Usage (from repo root):
#   ./backend/tests/run_integration_tests.sh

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

wait_for_backend() {
    local port="${BACKEND_PORT:-3004}"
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

# 1. Kill any existing backend
kill_backend

# 2. Start backend with mock provider (run from backend/ so dotenv finds .env)
export PROVIDER_TYPE=mock
(cd "$BACKEND_DIR" && cargo run) &
BACKEND_PID=$!

# 3. Wait for it to be ready
wait_for_backend

# 4. Run integration tests (from backend/ so dotenv and testkit can find .env)
(cd "$BACKEND_DIR" && cargo test --test integration -- --test-threads=1)
TEST_RESULT=$?

# 5. Kill the backend
kill "$BACKEND_PID" 2>/dev/null || true
kill_backend

if [ "$TEST_RESULT" -eq 0 ]; then
    echo "=== All integration tests passed ==="
else
    echo "=== Integration tests failed (exit code $TEST_RESULT) ==="
fi

exit "$TEST_RESULT"
