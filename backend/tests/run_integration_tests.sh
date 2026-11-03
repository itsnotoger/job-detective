#!/bin/bash
# Full integration test cycle: kill backend, start with mock, test, kill.
# Cross-platform: works on Git Bash (Windows) and native Unix.
#
# Lifecycle:
#   1. Kill any existing backend process
#   2. Snapshot user data READ-ONLY (integrity baseline — plan 0122 Inc 2)
#   3. Start backend with PROVIDER_TYPE=mock (reads port from backend/.env)
#   4. Wait for backend health check (GET /, up to 30s)
#   5. Run cargo test --test integration (passes remaining args through)
#   6. Kill the backend
#   7. Snapshot user data again and require BYTE-IDENTITY — a mismatch FAILS
#      the run even if every test passed (plan 0122 Inc 2)
#   8. Close stdout/stderr to flush downstream pipes (tail, etc.)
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

"$SCRIPT_DIR/lib/gate.sh" preflight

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

# ── Real-data integrity check (plan 0122 Inc 2) ─────────────────────────────
# The standing, executable proof that the suite never touches real (user)
# data: snapshot the user-owned rows — ALL rows/columns of
# calibration_questions and the 'default' user_background row — READ-ONLY
# (mode=ro) before the suite and after it, and require them to be
# byte-identical. A mismatch FAILS the run even if every test passed (the
# suite's own rows are stamped `created_by: 'test'` and cleaned up; any
# residual difference is a bug).
#
# Snapshots are direct read-only SQL under backend/target/tmp — they open no
# write lock and cannot modify the database.

SNAPSHOT_DIR="$BACKEND_DIR/target/tmp"
mkdir -p "$SNAPSHOT_DIR"

# sqlite3 needs a path it understands: a Windows path in a file: URI on Git
# Bash (cygpath -m), the POSIX path elsewhere.
DB_URI_PATH="$DB_FILE"
if command -v cygpath > /dev/null 2>&1; then
    DB_URI_PATH="$(cygpath -m "$DB_FILE")"
fi

snapshot_user_data() {
    local label="$1"
    if ! command -v sqlite3 > /dev/null 2>&1; then
        echo "ERROR: the integrity check requires the sqlite3 CLI, but it was not found on PATH." >&2
        exit 1
    fi
    sqlite3 "file:${DB_URI_PATH}?mode=ro" \
        "SELECT * FROM calibration_questions ORDER BY rowid" \
        > "$SNAPSHOT_DIR/calibration_questions_${label}.txt"
    sqlite3 "file:${DB_URI_PATH}?mode=ro" \
        "SELECT * FROM user_background WHERE key = 'default'" \
        > "$SNAPSHOT_DIR/user_background_${label}.txt"
}

# 1. Kill any existing backend
kill_backend

# 1b. Pre-snapshot the user data (READ-ONLY) — the integrity baseline.
snapshot_user_data "before"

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

# Never orphan the backend — an orphan wedges the next run. The INT/TERM trap
# kills it on Ctrl-C; the EXIT trap covers every other exit path (crash, or
# the normal-exit kill in step 5, which becomes a no-op double-kill).
trap 'kill $BACKEND_PID' INT TERM
trap 'kill "$BACKEND_PID" 2>/dev/null || true' EXIT

# 3. Wait for it to be ready
wait_for_backend

# 4. Run integration tests
# Disable set -e so cleanup always runs regardless of test outcome.
# timeout 480: hang backstop above the measured suite duration. The 166-test
# baseline was ~115s (measured 2026-10-04), but the now-258-test serial run
# (several generation / mock-hang cases) exceeds the old 240s cap — a full
# clean pass reaches the final test_scenarios region before it. Raised to 480
# to keep headroom while still catching a wedged test, which must not hang the
# gate indefinitely.
set +e
timeout 480 cargo test --manifest-path "$BACKEND_DIR/Cargo.toml" --test integration -- "${CARGO_ARGS[@]}" --test-threads=1
TEST_RESULT=$?
set -e

# 5. Kill the backend
kill "$BACKEND_PID" 2>/dev/null || true
kill_backend

# 6. Post-snapshot and compare: the user data must be byte-identical to the
#    pre-suite baseline — the suite is not allowed to add, remove, or rewrite
#    any user row (plan 0122 Inc 2). A mismatch FAILS the run even if every
#    test passed, and the diff is emitted for diagnosis.
snapshot_user_data "after"
INTEGRITY_RESULT=0
for table in calibration_questions user_background; do
    before_file="$SNAPSHOT_DIR/${table}_before.txt"
    after_file="$SNAPSHOT_DIR/${table}_after.txt"
    if ! cmp -s "$before_file" "$after_file"; then
        echo "=== INTEGRITY FAILURE: ${table} differs from its pre-suite snapshot ===" >&2
        echo "The suite touched real (user) data:" >&2
        diff -u "$before_file" "$after_file" >&2 || true
        INTEGRITY_RESULT=1
    fi
done

# The integrity check is a single test (plan 0122 Inc 2): when it fails, its
# result is emitted as ONE line, in the same shape a test result line takes —
# distinct from the suite's banners, so the verdict is never ambiguous.
if [ "$INTEGRITY_RESULT" -ne 0 ]; then
    echo "integrity test result: FAILED. 0 passed; 1 failed;"
fi

if [ "$TEST_RESULT" -eq 0 ] && [ "$INTEGRITY_RESULT" -eq 0 ]; then
    echo "=== All integration tests passed (user data intact) ==="
elif [ "$TEST_RESULT" -ne 0 ]; then
    echo "=== Integration tests failed (exit code $TEST_RESULT) ==="
fi

# Explicitly close stdout & stderr so downstream pipes (like tail) receive EOF immediately,
# even if orphaned child handles linger on Windows.
exec 1>&-
exec 2>&-

if [ "$TEST_RESULT" -ne 0 ]; then
    exit "$TEST_RESULT"
fi
exit "$INTEGRITY_RESULT"
