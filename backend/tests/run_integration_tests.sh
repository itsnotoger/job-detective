#!/bin/bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

"$SCRIPT_DIR/lib/gate.sh" preflight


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


parse_env() {
    local file="$1" key="$2" val
    if [ -f "$file" ]; then
        val=$(grep "^${key}=" "$file" 2>/dev/null | head -1 | sed "s/^${key}=//" | sed "s/^[\"']//;s/[\"']$//" | sed "s/#.*//" | tr -d '[:space:]')
        echo "$val"
    fi
}

wait_for_backend() {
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

fd_target() {
    readlink "/proc/$$/fd/$1" 2>/dev/null || echo ""
}


RUST_LOG=""
CARGO_ARGS=()
args=("$@")
i=0
while [ $i -lt ${#args[@]} ]; do
    arg="${args[$i]}"
    case "$arg" in
        --rust-log)
            i=$((i + 1))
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

VISIBILITY=false
if [ -n "$RUST_LOG" ]; then
    VISIBILITY=true
fi


echo "=== Integration Test Cycle ==="

PROJECT_ROOT="$(cd "$BACKEND_DIR/.." && pwd)"
DB_FILE="$PROJECT_ROOT/data/job_detective.db"
if [ ! -f "$DB_FILE" ]; then
    echo "ERROR: database not found at ${DB_FILE}" >&2
    echo "Run ./setup.sh first to provision the database." >&2
    exit 1
fi


SNAPSHOT_DIR="$BACKEND_DIR/target/tmp"
mkdir -p "$SNAPSHOT_DIR"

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

kill_backend

snapshot_user_data "before"

export PROVIDER_TYPE=mock
export FETCH_ALLOW_PRIVATE=1
export RUST_LOG="$RUST_LOG"
if [ "$VISIBILITY" = true ]; then
    out_target=$(fd_target 1)
    err_target=$(fd_target 2)

    if [[ $out_target == pipe:* && $out_target == "$err_target" ]]; then
        echo "VISIBILITY mode is not allowed with '2>&1 | ...' because stderr would share stdout's pipe and keep the caller waiting forever." >&2
        exit 1
    fi

    (exec cargo run --manifest-path "$BACKEND_DIR/Cargo.toml" < /dev/null >&2) &
else
    (exec cargo run --manifest-path "$BACKEND_DIR/Cargo.toml" < /dev/null >/dev/null 2>&1) &
fi

BACKEND_PID=$!

trap 'kill $BACKEND_PID' INT TERM
trap 'kill "$BACKEND_PID" 2>/dev/null || true' EXIT

wait_for_backend

# timeout 480: hang backstop with headroom over the suite's measured runtime
# (247s for the 289-test suite, 2026-12-06); short enough to catch a wedged
# test so it can't hang the gate indefinitely.
set +e
timeout 480 cargo test --manifest-path "$BACKEND_DIR/Cargo.toml" --test integration -- "${CARGO_ARGS[@]}" --test-threads=1
TEST_RESULT=$?
set -e

kill "$BACKEND_PID" 2>/dev/null || true
kill_backend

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

if [ "$INTEGRITY_RESULT" -ne 0 ]; then
    echo "integrity test result: FAILED. 0 passed; 1 failed;"
fi

if [ "$TEST_RESULT" -eq 0 ] && [ "$INTEGRITY_RESULT" -eq 0 ]; then
    echo "=== All integration tests passed (user data intact) ==="
elif [ "$TEST_RESULT" -ne 0 ]; then
    echo "=== Integration tests failed (exit code $TEST_RESULT) ==="
fi

exec 1>&-
exec 2>&-

if [ "$TEST_RESULT" -ne 0 ]; then
    exit "$TEST_RESULT"
fi
exit "$INTEGRITY_RESULT"
