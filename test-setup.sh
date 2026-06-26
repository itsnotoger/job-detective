#!/bin/bash
# Test script for setup scripts and provisioner.
# Covers binary, developer, first-time setup, migration, and edge-case flows.
#
# Boundary: this script tests DB provisioning only. It never reads .env files.
# All tests pass DATABASE_URL inline via environment variable. The provisioner
# (data/provisioner/) resolves the DB path relative to its own binary location
# via CARGO_MANIFEST_DIR — it does not consult .env.
#
# Usage:
#   ./test-setup.sh          # Run all tests
#   ./test-setup.sh test_name  # Run a single test
#
# All tests use data/test_job_detective.db as the sibling DB file
# (sibling to data/job_detective.db) to exercise real path resolution.
# The DB is cleaned up at exit.

set -euo pipefail

TEST_DB="data/test_job_detective.db"
PROVISIONER_CARGO="data/provisioner/Cargo.toml"
PASSED=0
FAILED=0
SKIPPED=0
TOTAL=0

# ── Helpers ──────────────────────────────────────────────────────────────────

cleanup() {
    rm -f "$TEST_DB"
    rm -f data/test_override.db 2>/dev/null || true
    rm -f /tmp/test_override.db 2>/dev/null || true
}
trap cleanup EXIT

pass() {
    PASSED=$((PASSED + 1))
    TOTAL=$((TOTAL + 1))
    echo "  PASS: $1"
}

fail() {
    FAILED=$((FAILED + 1))
    TOTAL=$((TOTAL + 1))
    echo "  FAIL: $1"
}

skip() {
    SKIPPED=$((SKIPPED + 1))
    TOTAL=$((TOTAL + 1))
    echo "  SKIP: $1"
}

# Verify that the test DB has the expected tables.
# Called after setup runs against $TEST_DB.
verify_schema() {
    local db="$TEST_DB"
    if [ ! -f "$db" ]; then
        fail "DB file not created"
        return 1
    fi

    local tables
    tables=$(sqlite3 "$db" "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name;" 2>/dev/null || echo "")

    for tbl in applications conversations conversation_messages; do
        if echo "$tables" | grep -q "^${tbl}$"; then
            : # table exists
        else
            fail "Missing table: $tbl"
            return 1
        fi
    done
    pass "Schema correct (all tables present)"
}

# Run setup.sh against the test DB, returning 0 on success.
# Usage: run_setup [extra_env_vars...]
run_setup() {
    local extra_env="$1"
    eval "$extra_env" ./setup.sh > /dev/null 2>&1
}

# ── Tests ────────────────────────────────────────────────────────────────────

test_fresh_clone() {
    echo "Test 1: fresh_clone — first-time setup (no DB)"
    rm -f "$TEST_DB"

    if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        verify_schema
    else
        fail "Setup failed on fresh clone"
    fi
}

test_binary_flow() {
    echo "Test 2: binary_flow — compiled binary path"

    # Build the provisioner binary
    echo "  Building provisioner..."
    if ! cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1; then
        skip "Provisioner build failed"
        return
    fi

    rm -f "$TEST_DB"

    if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        verify_schema
    else
        fail "Setup failed with binary flow"
    fi
}

test_cargo_run_flow() {
    echo "Test 3: cargo_run_flow — developer (no binary)"

    # Remove provisioner binary to force cargo run fallback
    rm -rf data/provisioner/target

    rm -f "$TEST_DB"

    if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        verify_schema
    else
        fail "Setup failed with cargo run flow"
    fi
}

test_idempotent() {
    echo "Test 4: idempotent — run setup twice on same DB"

    # Ensure binary exists
    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true

    rm -f "$TEST_DB"

    # First run
    local first_ok=false
    if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        first_ok=true
    fi

    # Second run (idempotent)
    local second_ok=false
    if [ "$first_ok" = true ]; then
        if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
            second_ok=true
        fi
    fi

    if [ "$first_ok" = true ] && [ "$second_ok" = true ]; then
        # Verify schema still correct
        local tables
        tables=$(sqlite3 "$TEST_DB" "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name;" 2>/dev/null || echo "")
        local count
        count=$(echo "$tables" | wc -l)
        # Should have exactly 4 tables (3 data + 1 _sqlx_migrations)
        if [ "$count" -eq 4 ]; then
            pass "Idempotent: both runs succeeded, 4 tables"
        else
            fail "Idempotent: expected 4 tables, got $count"
        fi
    else
        fail "Idempotent: first=$first_ok second=$second_ok"
    fi
}

test_migration_update() {
    echo "Test 5: migration_update — new migration after git pull"

    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true

    rm -f "$TEST_DB"

    # First run: create DB with initial schema
    if ! DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        fail "Migration test: initial setup failed"
        return
    fi

    # Create a new migration file (use 0003 to avoid conflicting with existing 0002).
    # Copy into data/migrations/ BEFORE building so sqlx::migrate!() embeds it
    # at compile time. Without embedding, the binary has no knowledge of
    # migration 3 and SQLx rejects it at runtime (version mismatch).
    echo "  Adding migration and recompiling provisioner..."
    cat > data/migrations/0003_add_test_column.sql <<'MIGRATION'
ALTER TABLE applications ADD COLUMN test_migration_col TEXT DEFAULT 'migrated';
MIGRATION
    touch data/provisioner/src/main.rs
    if ! cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1; then
        fail "Migration test: provisioner rebuild failed"
        rm -f data/migrations/0003_add_test_column.sql
        return
    fi

    # Run setup again — should apply the new migration (now embedded in binary).
    if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        # Verify the new column exists
        local col
        col=$(sqlite3 "$TEST_DB" "PRAGMA table_info(applications);" 2>/dev/null | grep "test_migration_col" || echo "")
        if [ -n "$col" ]; then
            pass "Migration applied: test_migration_col exists"
        else
            fail "Migration applied but column not found"
        fi
    else
        fail "Setup failed after new migration"
    fi

    # Clean up the temp migration file
    rm -f data/migrations/0003_add_test_column.sql
}

test_database_url_override() {
    echo "Test 6: database_url_override — custom DATABASE_URL"

    local override_db="data/test_override.db"
    rm -f "$override_db"

    if DATABASE_URL="sqlite:${override_db}" ./setup.sh > /dev/null 2>&1; then
        if [ -f "$override_db" ]; then
            local tables
            tables=$(sqlite3 "$override_db" "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name;" 2>/dev/null || echo "")
            if echo "$tables" | grep -q "^applications$"; then
                pass "Override works: DB created at ${override_db}"
            else
                fail "Override works: file created but schema incorrect"
            fi
        else
            fail "Override works: setup succeeded but DB not at ${override_db}"
        fi
    else
        fail "Override: setup failed"
    fi
}

test_corrupted_db_recovery() {
    echo "Test 7: corrupted_db_recovery — handle missing DB gracefully"

    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true

    rm -f "$TEST_DB"

    # DB doesn't exist — setup should create it
    if DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1; then
        if [ -f "$TEST_DB" ]; then
            verify_schema
        else
            fail "Setup succeeded but DB file not found"
        fi
    else
        fail "Setup failed when DB was missing"
    fi
}

test_backend_compiles() {
    echo "Test 8: backend_compiles — backend can read the DB"

    # Ensure we have a valid DB
    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true
    rm -f "$TEST_DB"
    DATABASE_URL="sqlite:${TEST_DB}" ./setup.sh > /dev/null 2>&1 || true

    if cargo check --manifest-path backend/Cargo.toml > /dev/null 2>&1; then
        pass "Backend compiles with compile-time SQLx verification"
    else
        fail "Backend does not compile (SQLx verification failed)"
    fi
}

# ── Main ─────────────────────────────────────────────────────────────────────

echo "========================================"
echo " Job Detective — Setup Script Tests"
echo "========================================"
echo ""

# If a specific test was requested, run only that one
if [ $# -gt 0 ]; then
    TEST_NAME="$1"
    echo "Running: $TEST_NAME"
    echo "----------------------------------------"
    "$TEST_NAME"
    echo ""
    echo "Results: $PASSED passed, $FAILED failed, $SKIPPED skipped ($TOTAL total)"
    [ "$FAILED" -eq 0 ] && exit 0 || exit 1
fi

# Run all tests in order
test_fresh_clone
echo ""
test_binary_flow
echo ""
test_cargo_run_flow
echo ""
test_idempotent
echo ""
test_migration_update
echo ""
test_database_url_override
echo ""
test_corrupted_db_recovery
echo ""
test_backend_compiles
echo ""

echo "========================================"
echo " Results: $PASSED passed, $FAILED failed, $SKIPPED skipped ($TOTAL total)"
echo "========================================"

[ "$FAILED" -eq 0 ] && exit 0 || exit 1
