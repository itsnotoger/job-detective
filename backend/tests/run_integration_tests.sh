#!/bin/bash
# Full integration test cycle: kill backend, start with mock, test, kill.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Lifecycle:
#   1. Kill any existing backend process
#   2. Start backend with PROVIDER_TYPE=mock (reads port from backend/.env)
#   3. Wait for backend health check (GET /, up to 30s)
#   4. Run cargo test --test integration (passes remaining args through)
#   5. Kill the backend
#   6. Close stdout/stderr to flush downstream pipes (tail, etc.)
#
# Flags (parsed and removed before passing to cargo test):
#   --rust-log=<level> Set RUST_LOG level explicitly (error, warn, info, debug, trace).
#                      Also enables visibility.
#
# Default (no flags): RUST_LOG=error, backend output suppressed entirely.
#
# Excess args are passed through to `cargo test --test integration` unchanged.

set -euo pipefail

# Resolve the script's directory so we can find backend/.env and backend/Cargo.toml
# regardless of where the script is invoked from.
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

LOCK_FILE="$BACKEND_DIR/target/validation.lock" # only Validation agent is allowed to touch this
if [ ! -f "$LOCK_FILE" ]; then
    echo "ERROR: run the Validation agent before proceeding to run tests (no file)" >&2
    exit 1
fi
LOCK_VALUE=$(tr -d '[:space:]' < "$LOCK_FILE")
if [ "$LOCK_VALUE" = "1" ]; then
    echo "ERROR: run the Validation agent before proceeding to run tests" >&2
    exit 1
fi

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

# Linux-only visibility plumbing: /proc is absent on Windows (Git Bash), so
# fd_target always returns "" there and the merged-pipe refusal below is a
# no-op — kept as-is for Unix.
fd_target() {
    readlink "/proc/$$/fd/$1" 2>/dev/null || echo ""
}

# ── Parse flags ───────────────────────────────────────────────────────────────

# --rust-log=<level>: set verbosity explicitly (also enables visibility)
# Everything else goes to cargo test.
RUST_LOG=""
CARGO_ARGS=()
args=("$@")
i=0
while [ $i -lt ${#args[@]} ]; do
    arg="${args[$i]}"
    case "$arg" in
        --rust-log)
            i=$((i + 1))
            # Accept next arg only if it's a valid RUST_LOG level
            if [ $i -lt ${#args[@]} ]; then
                case "${args[$i]}" in
                    error|warn|info|debug|trace)
                        RUST_LOG="${args[$i]}"
                        ;;
                    *)
                        echo "ERROR: --rust-log requires a valid level: error, warn, info, debug, trace" >&2
                        exit 1
                        ;;
                esac
            else
                echo "ERROR: --rust-log requires a level argument" >&2
                exit 1
            fi
            ;;
        --rust-log=*)
            RUST_LOG="${arg#--rust-log=}"
            case "$RUST_LOG" in
                error|warn|info|debug|trace) ;;
                *)
                    echo "ERROR: --rust-log requires a valid level: error, warn, info, debug, trace" >&2
                    exit 1
                    ;;
            esac
            ;;
        *)
            CARGO_ARGS+=("$arg")
            ;;
    esac
    i=$((i + 1))
done

# Visibility: enabled whenever RUST_LOG is set (implies you want to see it)
VISIBILITY=false
if [ -n "$RUST_LOG" ]; then
    VISIBILITY=true
fi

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

# 2. Start backend with mock provider. The binary resolves backend/.env via
# CARGO_MANIFEST_DIR, so the manifest path is all that pins the location.
export PROVIDER_TYPE=mock
export RUST_LOG="$RUST_LOG"
if [ "$VISIBILITY" = true ]; then
    out_target=$(fd_target 1)
    err_target=$(fd_target 2)

    # Refuse only when stderr has been merged into the same pipe as stdout.
    # Linux-only: /proc is absent on Windows, so both targets are "" and this
    # check is a no-op there.
    if [[ $out_target == pipe:* && $out_target == "$err_target" ]]; then
        echo "VISIBILITY mode is not allowed with '2>&1 | ...' because stderr would share stdout's pipe and keep the caller waiting forever." >&2
        exit 1
    fi

    (exec cargo run --manifest-path "$BACKEND_DIR/Cargo.toml" < /dev/null >&2) &
else
    (exec cargo run --manifest-path "$BACKEND_DIR/Cargo.toml" < /dev/null >/dev/null 2>&1) &
fi

BACKEND_PID=$!

# Never orphan the backend — an orphan wedges validation.lock for the next
# run. The INT/TERM trap kills it on Ctrl-C; the EXIT trap covers every other
# exit path (crash, or the normal-exit kill in step 5, which becomes a
# no-op double-kill).
trap 'kill $BACKEND_PID' INT TERM
trap 'kill "$BACKEND_PID" 2>/dev/null || true' EXIT

# 3. Wait for it to be ready
wait_for_backend

# Set validation lock to 1 to prevent re-runs (must happen before tests).
echo "1" > "$LOCK_FILE"

# 4. Run integration tests
# Disable set -e so cleanup always runs regardless of test outcome.
# timeout 90: hang backstop above the ≤1-minute suite budget (CLAUDE.md) —
# a wedged test must not hang the gate indefinitely.
set +e
timeout 90 cargo test --manifest-path "$BACKEND_DIR/Cargo.toml" --test integration -- "${CARGO_ARGS[@]}" --test-threads=1
TEST_RESULT=$?
set -e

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
