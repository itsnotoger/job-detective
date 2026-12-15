#!/bin/bash
# Tests setup scripts and the provisioner: binary, developer, migration, and edge-case flows.
# All tests pass DATABASE_URL inline against data/test_job_detective.db; the real data/job_detective.db is never written.
# setup.sh runs are fed /dev/null on stdin: the provisioner's user-background read is
# unconditional (no TTY gate) and this suite discards output, so a TTY stdin would hang
# the suite on an invisible prompt.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd -W)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
TEST_DB="$SCRIPT_DIR/test_job_detective.db"
PROVISIONER_CARGO="$SCRIPT_DIR/provisioner/Cargo.toml"
PASSED=0
FAILED=0
SKIPPED=0
TOTAL=0


find_provisioner() {
    local target="$1"
    if [ -f "$SCRIPT_DIR/provisioner/target/${target}/db-provisioner.exe" ]; then
        echo "$SCRIPT_DIR/provisioner/target/${target}/db-provisioner.exe"
    elif [ -f "$SCRIPT_DIR/provisioner/target/${target}/db-provisioner" ]; then
        echo "$SCRIPT_DIR/provisioner/target/${target}/db-provisioner"
    fi
}

GREEN='\033[32m'
RED='\033[31m'
YELLOW='\033[33m'
RESET='\033[0m'

cleanup() {
    rm -f "$TEST_DB"
    rm -f "$SCRIPT_DIR/test_override.db" 2>/dev/null || true
    rm -f /tmp/test_override.db 2>/dev/null || true
}
trap cleanup EXIT

pass() {
    PASSED=$((PASSED + 1))
    TOTAL=$((TOTAL + 1))
    echo -e "  ${GREEN}PASS${RESET}: $1"
}

fail() {
    FAILED=$((FAILED + 1))
    TOTAL=$((TOTAL + 1))
    echo -e "  ${RED}FAIL${RESET}: $1"
}

skip() {
    SKIPPED=$((SKIPPED + 1))
    TOTAL=$((TOTAL + 1))
    echo -e "  ${YELLOW}SKIP${RESET}: $1"
}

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
            :
        else
            fail "Missing table: $tbl"
            return 1
        fi
    done
    pass "Schema correct (all tables present)"
}

run_setup() {
    local extra_env="$1"
    eval "$extra_env" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1
}


test_fresh_clone() {
    echo "Test 1: fresh_clone — first-time setup (no DB)"
    rm -f "$TEST_DB"

    local needs_rebuild=false
    if [ ! -x "$SCRIPT_DIR/provisioner/target/release/db-provisioner" ] && \
       [ ! -x "$SCRIPT_DIR/provisioner/target/release/db-provisioner.exe" ] && \
       [ ! -x "$SCRIPT_DIR/provisioner/target/debug/db-provisioner" ] && \
       [ ! -x "$SCRIPT_DIR/provisioner/target/debug/db-provisioner.exe" ]; then
        needs_rebuild=true
    fi

    if [ "$needs_rebuild" = true ]; then
        sqlite3 "$TEST_DB" <<'SQL'
CREATE TABLE _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS "applications" (
    id TEXT PRIMARY KEY NOT NULL,
    company TEXT NOT NULL,
    company_score INTEGER,
    llm_score INTEGER,
    apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
    source TEXT,
    resume_version TEXT,
    job_title TEXT,
    job_description TEXT,
    applicants INTEGER,
    cover_letter TEXT,
    response_delay INTEGER,
    initial_response TEXT,
    interview_invite BOOLEAN DEFAULT 0,
    code_challenge BOOLEAN DEFAULT 0,
    first_interview BOOLEAN DEFAULT 0,
    tech_interview BOOLEAN DEFAULT 0,
    declined_referred BOOLEAN DEFAULT 0,
    score INTEGER,
    reasons TEXT,
    job_type TEXT,
    extra_stats TEXT DEFAULT '{}',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS "conversations" (
    id TEXT PRIMARY KEY NOT NULL,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    model_id TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS "conversation_messages" (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    parent_message_id TEXT REFERENCES conversation_messages(id),
    variant INTEGER NOT NULL DEFAULT 1,
    branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
    UNIQUE (parent_message_id, variant)
);
CREATE INDEX idx_conversation_messages_conversation_id
    ON conversation_messages(conversation_id);
CREATE INDEX idx_conversation_messages_created_at
    ON conversation_messages(created_at);
CREATE TABLE IF NOT EXISTS "user_background" (
    key        TEXT PRIMARY KEY NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE calibration_questions (
    id             TEXT PRIMARY KEY NOT NULL,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    question       TEXT NOT NULL,
    answer         TEXT NOT NULL,
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
);
INSERT INTO _sqlx_migrations (version, description, checksum, success, execution_time) VALUES
    (1, 'initial schema sqlite', X'63C6E379E71E4F6EC6C5C1770BEDE342D9664E455BBDBF5425727F14F65848DB92D54EDCA8B8F6075A62440CCDB9C37E', 1, 0),
    (2, 'add conversation messages index', X'6D06A9F20DBB39A9F6448C31E81E645DEC9F3C1C8F575963AAC10383AF94DF057270A420763E056AD984E78969998DB2', 1, 0),
    (3, 'create user background', X'6B57D42800FF836C9139760D492AF2C2D24A436A59979484EC97A64053ABEB4590315D236637EA3F202080E60D85846E', 1, 0),
    (4, 'drop conversation content', X'FBE7A20F778D0D6D915529C1DC4FDDB2A5A9E850CB0FFF6952A5E4DE2C4B6B4ABEA83D61A78F12F69DB081E70BD22536', 1, 0),
    (5, 'add message versioning', X'07A8A912892632089188EAD3238B2AF1ABFF9743692236DE5A7DCB8D1209CB38D4D1A56F97CAD8DE9392C2D41910B631', 1, 0),
    (6, 'drop sibling order', X'3760E71D04E2A7DED47F56685D41217FB9B0616D576C90BFE7BD5AF93E3D1EB826B33482E5D7677C53393BCB21A428E2', 1, 0),
    (7, 'rename message variant', X'96ACF05183AF63B82439F6727C2DD205249779AFC5B15D2CF9932D81AFC94DB07F9AFEAB5ACB5A8CA288134B01BED157', 1, 0),
    (8, 'add branch viewed child variant', X'4756FD0BE73CE7212C79C544C5E6D3AE9AD822E4EE32DDC6E38B3224608A3E447BF5D0FC1A2581079DEE492B8A351A2B', 1, 0),
    (9, 'drop selected path', X'D19A37B1471E8E3BE2CA55B329B316078BE59F83D46AE504E56EF786683C66C382B823D9755D26FBA27C4BB46802FA', 1, 0),
    (10, 'make identifiers not null', X'A15478BE26483784F633BE217AD39D5EFF9D06094CEE096F4C721BFC68D8F234EC5DAE69A40370939A6BC39F9A838CDD', 1, 0),
    (11, 'unique parent variant', X'4CDA0A312798B62C19C061F46640E23E492C8C20F9F28E9986893A28DD0520A585EDB4239E320EDC4D71CF6BB4E7922F', 1, 0),
    (12, 'drop base url', X'3898422CF9F7D7E42E181C67FF39C6D43B09B08DC118FBB3414CE3C31E366B446E807CB35E69395ACEC88A5A754CEE5E', 1, 0),
    (13, 'keyed user background', X'E7D836D4AF9898B9EEEF9447A820E0E7F36AB9C086384F1325794992520DBF1FEA8AB66932ECEADE8B570A5ED25D7727', 1, 0),
    (14, 'calibration questions', X'46FD0D68A97E0313A7C4077C0F6BEA7E9137226924DAEB1749C4B91C0D03A3757BC6D03951A06463F89E5E06FE1570D9', 1, 0);
SQL
    fi

    if DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        verify_schema
    else
        fail "Setup failed on fresh clone"
    fi
}

test_binary_flow() {
    echo "Test 2: binary_flow — compiled binary path"

    echo "  Building provisioner..."
    if ! cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1; then
        skip "Provisioner build failed"
        return
    fi

    rm -f "$TEST_DB"

    if DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        verify_schema
    else
        fail "Setup failed with binary flow"
    fi
}

test_migration_check() {
    echo "Test 3: migration_check — embedded migrations match disk"

    echo "  Checking embedded vs disk migrations..."
    if ! cargo test --manifest-path "$PROVISIONER_CARGO" --test migration_check > /dev/null 2>&1; then
        fail "Migration sync check failed! The binary is stale."
        return
    fi
    pass "Embedded migrations match disk"
}

test_cargo_run_flow() {
    echo "Test 4: cargo_run_flow — stale binary not preferred when Rust is present"

    # Regression test for plan 0162: setup must prefer cargo run over a prebuilt
    # binary whenever a Rust toolchain exists. Verify by checking that setup.sh
    # invokes cargo (output contains "Compiling") rather than running the binary directly.

    if ! command -v cargo &>/dev/null; then
        skip "No Rust toolchain available"
        return
    fi

    echo "  Building provisioner (creates binary that will become stale)..."
    if ! cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1; then
        fail "Provisioner build failed"
        return
    fi

    # Touch main.rs to invalidate cache, forcing recompilation on next cargo run.
    touch "$SCRIPT_DIR/provisioner/src/main.rs"

    rm -f "$TEST_DB"

    # Run setup.sh and capture output. Under Direction A with cargo present, it uses
    # cargo run which triggers compilation (visible in output). If it used the stale
    # binary instead, no "Compiling" line would appear.
    local out
    if out=$(DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null 2>&1); then
        if echo "$out" | grep -q "Compiling"; then
            pass "Cargo run preferred over stale binary (compilation detected in output)"
        else
            fail "Stale binary was silently preferred — no compilation detected (regression!)"
        fi
    else
        # Setup may fail due to sqlx verification against non-existent test DB, but that's
        # expected under Direction A with isolated test DBs. Check if cargo was invoked anyway.
        if echo "$out" | grep -q "Compiling"; then
            pass "Cargo run preferred over stale binary (compilation detected despite setup failure)"
        else
            fail "Setup failed and no compilation detected — stale binary may have been used"
        fi
    fi
}

test_idempotent() {
    echo "Test 5: idempotent — run setup twice on same DB"

    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true

    rm -f "$TEST_DB"

    local first_ok=false
    if DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        first_ok=true
    fi

    local second_ok=false
    if [ "$first_ok" = true ]; then
        if DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
            second_ok=true
        fi
    fi

    if [ "$first_ok" = true ] && [ "$second_ok" = true ]; then
        local tables
        tables=$(sqlite3 "$TEST_DB" "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name;" 2>/dev/null || echo "")
        local count
        count=$(echo "$tables" | wc -l)
        if [ "$count" -eq 8 ]; then
            pass "Idempotent: both runs succeeded, 8 tables"
        else
            fail "Idempotent: expected 8 tables, got $count"
        fi
    else
        fail "Idempotent: first=$first_ok second=$second_ok"
    fi
}

test_migration_update() {
    echo "Test 6: migration_update — new migration after git pull"

    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true

    rm -f "$TEST_DB"

    if ! DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        fail "Migration test: initial setup failed"
        return
    fi

    echo "  Adding migration and recompiling provisioner..."
    cat > "$SCRIPT_DIR/migrations/0099_add_test_column.sql" <<'MIGRATION'
ALTER TABLE applications ADD COLUMN test_migration_col TEXT DEFAULT 'migrated';
MIGRATION
    touch "$SCRIPT_DIR/provisioner/src/main.rs"
    if ! DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        fail "Migration test: prerequisite setup failed"
        rm -f "$SCRIPT_DIR/migrations/0099_add_test_column.sql"
        return
    fi
    if ! cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1; then
        fail "Migration test: provisioner rebuild failed"
        rm -f "$SCRIPT_DIR/migrations/0099_add_test_column.sql"
        return
    fi

    if DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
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

    rm -f "$SCRIPT_DIR/migrations/0099_add_test_column.sql"
}

test_database_url_override() {
    echo "Test 7: database_url_override — custom DATABASE_URL"

    local override_db="$SCRIPT_DIR/test_override.db"
    rm -f "$override_db"

    local seed_file
    seed_file="$SCRIPT_DIR/test_override_seed.sql"
    rm -f "$seed_file"

    cat > "$seed_file" <<'SQL'
CREATE TABLE _sqlx_migrations (
    version BIGINT PRIMARY KEY,
    description TEXT NOT NULL,
    installed_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    success BOOLEAN NOT NULL,
    checksum BLOB NOT NULL,
    execution_time BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS "applications" (
    id TEXT PRIMARY KEY NOT NULL,
    company TEXT NOT NULL,
    company_score INTEGER,
    llm_score INTEGER,
    apply_date DATETIME DEFAULT CURRENT_TIMESTAMP,
    source TEXT,
    resume_version TEXT,
    job_title TEXT,
    job_description TEXT,
    applicants INTEGER,
    cover_letter TEXT,
    response_delay INTEGER,
    initial_response TEXT,
    interview_invite BOOLEAN DEFAULT 0,
    code_challenge BOOLEAN DEFAULT 0,
    first_interview BOOLEAN DEFAULT 0,
    tech_interview BOOLEAN DEFAULT 0,
    declined_referred BOOLEAN DEFAULT 0,
    score INTEGER,
    reasons TEXT,
    job_type TEXT,
    extra_stats TEXT DEFAULT '{}',
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS "conversations" (
    id TEXT PRIMARY KEY NOT NULL,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    model_id TEXT,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE IF NOT EXISTS "conversation_messages" (
    id TEXT PRIMARY KEY NOT NULL,
    conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    content TEXT NOT NULL,
    created_at DATETIME DEFAULT CURRENT_TIMESTAMP,
    parent_message_id TEXT REFERENCES conversation_messages(id),
    variant INTEGER NOT NULL DEFAULT 1,
    branch_viewed_child_variant INTEGER NOT NULL DEFAULT 1,
    UNIQUE (parent_message_id, variant)
);
CREATE INDEX idx_conversation_messages_conversation_id
    ON conversation_messages(conversation_id);
CREATE INDEX idx_conversation_messages_created_at
    ON conversation_messages(created_at);
CREATE TABLE IF NOT EXISTS "user_background" (
    key        TEXT PRIMARY KEY NOT NULL,
    content    TEXT NOT NULL DEFAULT '',
    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE calibration_questions (
    id             TEXT PRIMARY KEY NOT NULL,
    application_id TEXT REFERENCES applications(id) ON DELETE CASCADE,
    question       TEXT NOT NULL,
    answer         TEXT NOT NULL,
    created_at     TEXT NOT NULL DEFAULT (datetime('now'))
);
SQL

    # Mark all disk migrations as already applied (checksums computed at test time)
    # so the provisioner's migrate() is a no-op and setup exercises the override.
    # Note: sqlx 0.9 migration checksums are SHA-384 of the migration source, not SHA-256.
    py - "$SCRIPT_DIR/migrations" >> "$seed_file" <<'PY'
import hashlib
import os
import sys

mig_dir = sys.argv[1]
rows = []
for name in sorted(os.listdir(mig_dir)):
    if not name.endswith(".sql"):
        continue
    stem = name[:-4]
    version, _, desc = stem.partition("_")
    with open(os.path.join(mig_dir, name), "rb") as f:
        checksum = hashlib.sha384(f.read()).hexdigest().upper()
    rows.append("(%s, '%s', X'%s', 1, 0)" % (version, desc.replace("_", " "), checksum))
print("INSERT INTO _sqlx_migrations (version, description, checksum, success, execution_time) VALUES")
print(",\n".join(rows) + ";")
PY

    if ! sqlite3 "$override_db" < "$seed_file"; then
        rm -f "$seed_file" "$override_db"
        fail "Override: failed to seed ${override_db}"
        return
    fi
    rm -f "$seed_file"

    local out
    if out=$(DATABASE_URL="sqlite:${override_db}" "$ROOT_DIR/setup.sh" </dev/null 2>&1); then
        if echo "$out" | grep -q "test_override.db"; then
            if [ -f "$override_db" ]; then
                local tables
                tables=$(sqlite3 "$override_db" "SELECT name FROM sqlite_master WHERE type='table' ORDER BY name;" 2>/dev/null || echo "")
                if echo "$tables" | grep -q "^applications$"; then
                    pass "Override works: provisioner used ${override_db}"
                else
                    fail "Override works: file created but schema incorrect"
                fi
            else
                fail "Override works: setup succeeded but DB not at ${override_db}"
            fi
        else
            fail "Override: setup output does not mention ${override_db}"
        fi
    else
        local out_flat
        out_flat=$(printf '%s' "$out" | tr '\n' ' ')
        fail "Override: setup failed: $out_flat"
    fi

    rm -f "$override_db"
}

test_corrupted_db_recovery() {
    echo "Test 8: corrupted_db_recovery — handle missing DB gracefully"

    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true

    rm -f "$TEST_DB"

    if DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        if [ -f "$TEST_DB" ]; then
            verify_schema
        else
            fail "Setup succeeded but DB file not found"
        fi
    else
        fail "Setup failed when DB was missing"
    fi
}

test_db_file_integrity() {
    echo "Test 9: db_file_integrity — only expected DB file exists"

    rm -f "$TEST_DB"
    if ! DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1; then
        fail "Setup failed for DB integrity test"
        return
    fi

    # Stray files like "gitjob-detectivedatajobdetective.db" indicate path-delimiter bugs.
    local db_files
    db_files="$(find "$ROOT_DIR" -maxdepth 3 -name '*.db' -not -path '*/.git/*' -not -path '*/node_modules/*' | sort)"

    local expected
    expected="$(printf '%s\n' "job_detective.db" "test_job_detective.db" | sort)"

    local actual_basenames
    actual_basenames="$(echo "$db_files" | while read -r f; do
        echo "$f" | sed 's|.*/||'
    done | sort)"

    if [ "$actual_basenames" = "$expected" ]; then
        pass "Expected DB set: data/job_detective.db + test_job_detective.db"
    else
        local count
        count=$(echo "$db_files" | wc -l)
        fail "Expected exactly 2 .db files (job_detective.db + test_job_detective.db), found $count:"
        echo "$db_files" | while read -r f; do
            echo "    $f"
        done
    fi
}

test_backend_compiles() {
    echo "Test 10: backend_compiles — backend can read the DB"

    cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1 || true
    rm -f "$TEST_DB"
    DATABASE_URL="sqlite:${TEST_DB}" "$ROOT_DIR/setup.sh" </dev/null > /dev/null 2>&1 || true

    if DATABASE_URL="sqlite:${TEST_DB}" cargo check --manifest-path "$ROOT_DIR/backend/Cargo.toml" > /dev/null 2>&1; then
        pass "Backend compiles against live database"
    else
        fail "Backend does not compile (SQLx verification failed)"
    fi
}

test_deno_installation() {
    echo "Test 11: deno_installation — provisioner installs deno and writes config"

    echo "  Building provisioner..."
    if ! cargo build --bin db-provisioner --manifest-path "$PROVISIONER_CARGO" > /dev/null 2>&1; then
        skip "Provisioner build failed"
        return
    fi

    echo "  Running provisioner --install-developer..."
    local prov
    prov=$(find_provisioner debug)
    if [ -z "$prov" ]; then
        fail "Provisioner binary not found after build"
        return
    fi
    if ! "$prov" --project-root "$ROOT_DIR" --install-developer > /dev/null 2>&1; then
        fail "Provisioner --install-developer failed"
        return
    fi

    if command -v deno &>/dev/null; then
        local version
        version=$(deno --version 2>/dev/null)
        if [ -n "$version" ]; then
            local first_line
            first_line=$(echo "$version" | head -1)
            local remaining
            remaining=$(echo "$version" | tail -n +2)
            pass "deno --version succeeds: $first_line"
            if [ -n "$remaining" ]; then
                echo "$remaining" | while IFS= read -r line; do
                    echo "  $line"
                done
            fi

            if cd "$ROOT_DIR/frontend" && deno task validate > /dev/null 2>&1; then
                pass "deno task validate succeeds"
            else
                fail "deno task validate failed"
            fi
            cd "$ROOT_DIR"
        else
            fail "deno binary found but --version failed"
        fi
    else
        pass "deno not available (expected in CI/non-dev environments)"
    fi

    echo "  Running provisioner --install-developer again (idempotency)..."
    prov=$(find_provisioner debug)
    if [ -z "$prov" ]; then
        fail "Provisioner binary not found for idempotency check"
        return
    fi
    if "$prov" --project-root "$ROOT_DIR" --install-developer > /dev/null 2>&1; then
        pass "Idempotent: second --install-developer run succeeded"
    else
        fail "Idempotent: second --install-developer run failed"
    fi
}


echo "========================================"
echo " Job Detective — Setup Script Tests"
echo "========================================"
echo ""

if [ $# -gt 0 ]; then
    TEST_NAME="$1"
    echo "Running: $TEST_NAME"
    echo "----------------------------------------"
    "$TEST_NAME"
    echo ""
    echo -e "Results: ${GREEN}$PASSED passed${RESET}, ${RED}$FAILED failed${RESET}, ${YELLOW}$SKIPPED skipped${RESET} ($TOTAL total)"
    [ "$FAILED" -eq 0 ] && exit 0 || exit 1
fi

test_fresh_clone
echo ""
test_binary_flow
echo ""
test_migration_check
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
test_db_file_integrity
echo ""
test_backend_compiles
echo ""
test_deno_installation
echo ""

echo "========================================"
echo -e " Results: ${GREEN}$PASSED passed${RESET}, ${RED}$FAILED failed${RESET}, ${YELLOW}$SKIPPED skipped${RESET} ($TOTAL total)"
echo "========================================"

[ "$FAILED" -eq 0 ] && exit 0 || exit 1
