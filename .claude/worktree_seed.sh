#!/bin/bash
# Seed a fresh linked git worktree with the untracked local artifacts the
# backend needs but git never carries:
#   backend/.env           — copy of the main checkout's .env with a
#                            deterministic, collision-free BACKEND_PORT, so the
#                            worktree backend never shares the main port
#   frontend/.jd-config.js — port config matching the new BACKEND_PORT
#   backend/Cargo.lock     — byte-identical copy of the main checkout's
#   .plans/                — copy of the main checkout's plans, so worktree
#                            agents read the canonical plans instead of the
#                            stale git-shadow copy; re-synced on every run
#
# Idempotent: .env/.jd-config.js/Cargo.lock skip-if-exists with a stderr
# notice, never overwritten; .plans is re-synced (copy-overwrite) on every run, never deleting worktree-local files. Run from inside the linked worktree (e.g. via the PostToolUse hook on EnterWorktree).

set -euo pipefail

WORKTREE_DIR="$PWD"

# ── Step 1: verify we are in a linked worktree, not the main checkout ────────
# In the main checkout, --git-common-dir resolves inside the checkout; in a
# linked worktree it resolves to the main checkout's .git (outside).
COMMON_DIR_ABS="$(cd "$(git rev-parse --git-common-dir)" && pwd)"
case "$COMMON_DIR_ABS" in
    "$WORKTREE_DIR"/*)
        echo "worktree_seed.sh must be run from inside a linked worktree" >&2
        exit 1
        ;;
esac

# ── Step 2: locate the main checkout (first entry of the porcelain list) ─────
# --show-toplevel emits the same path format as `git worktree list --porcelain`,
# so comparisons below are format-safe ($PWD may differ, e.g. POSIX style in
# Git Bash vs Windows style in git output).
TOPLEVEL="$(git rev-parse --show-toplevel)"
MAIN_DIR="$(git worktree list --porcelain | awk '/^worktree /{print $2; exit}')"
if [ -z "$MAIN_DIR" ]; then
    echo "ERROR: could not determine main checkout from 'git worktree list --porcelain'" >&2
    exit 1
fi
if [ "$MAIN_DIR" = "$TOPLEVEL" ]; then
    echo "ERROR: main checkout and current worktree are the same directory: $MAIN_DIR" >&2
    exit 1
fi

# ── Step 3: the main checkout must have a provisioned backend/.env ───────────
MAIN_ENV="$MAIN_DIR/backend/.env"
if [ ! -f "$MAIN_ENV" ]; then
    echo "main checkout has no backend/.env (run ./setup.sh in $MAIN_DIR first)" >&2
    exit 1
fi

# ── Step 4: deterministic port from the worktree path, bumped on collisions ──
# h16 = first 4 hex chars of md5(worktree path) as decimal → 3001..63000.
H16_HEX="$(printf '%s' "$WORKTREE_DIR" | md5sum | awk '{print substr($1, 1, 4)}')"
PORT=$((3001 + 16#$H16_HEX % 60000))

# Collect every port already in use: main's BACKEND_PORT plus the BACKEND_PORT
# of every other worktree that has a backend/.env.
TAKEN_PORTS=()
MAIN_PORT="$(sed -n 's/^BACKEND_PORT=//p' "$MAIN_ENV" | head -1)"
if [ -n "$MAIN_PORT" ]; then
    TAKEN_PORTS+=("$MAIN_PORT")
fi
while IFS= read -r WT; do
    if [ "$WT" != "$TOPLEVEL" ] && [ -f "$WT/backend/.env" ]; then
        WT_PORT="$(sed -n 's/^BACKEND_PORT=//p' "$WT/backend/.env" | head -1)"
        if [ -n "$WT_PORT" ]; then
            TAKEN_PORTS+=("$WT_PORT")
        fi
    fi
done < <(git worktree list --porcelain | awk '/^worktree /{print $2}')

while :; do
    COLLIDES=0
    for TAKEN in ${TAKEN_PORTS[@]+"${TAKEN_PORTS[@]}"}; do
        if [ "$PORT" = "$TAKEN" ]; then
            COLLIDES=1
            break
        fi
    done
    if [ "$COLLIDES" -eq 1 ]; then
        PORT=$((PORT + 1))
    else
        break
    fi
done

# ── Step 5: seed (idempotent — existing targets are skipped) ─────────────────

# 5a. backend/.env — main's content with the first BACKEND_PORT= line rewritten.
WT_ENV="$WORKTREE_DIR/backend/.env"
if [ -e "$WT_ENV" ]; then
    echo "skip backend/.env (already exists)" >&2
else
    if ! awk -v PORT="$PORT" '
        !done && /^BACKEND_PORT=/ { print "BACKEND_PORT=" PORT; done = 1; next }
        { print }
        END { if (!done) exit 1 }
    ' "$MAIN_ENV" > "$WT_ENV"; then
        rm -f "$WT_ENV"
        echo "ERROR: $MAIN_ENV has no BACKEND_PORT line; refusing to write a partial .env" >&2
        exit 1
    fi
    echo "seeded backend/.env (port $PORT)"
fi

# 5b. frontend/.jd-config.js — must point the frontend at THIS worktree's backend.
WT_CONFIG="$WORKTREE_DIR/frontend/.jd-config.js"
if [ -e "$WT_CONFIG" ]; then
    echo "skip frontend/.jd-config.js (already exists)" >&2
else
    printf 'window.__JD_CONFIG__ = { port: %s };\n' "$PORT" > "$WT_CONFIG"
    echo "seeded frontend/.jd-config.js (port $PORT)"
fi

# 5c. backend/Cargo.lock — byte-identical copy of the main checkout's.
WT_LOCK="$WORKTREE_DIR/backend/Cargo.lock"
MAIN_LOCK="$MAIN_DIR/backend/Cargo.lock"
if [ -e "$WT_LOCK" ]; then
    echo "skip backend/Cargo.lock (already exists)" >&2
elif [ ! -f "$MAIN_LOCK" ]; then
    echo "notice: main checkout has no backend/Cargo.lock; skipping" >&2
else
    cp "$MAIN_LOCK" "$WT_LOCK"
    echo "seeded backend/Cargo.lock"
fi

# 5d. .plans — re-synced (copy-overwrite) on every run, so worktree agents
#     read the main checkout's canonical plans instead of the stale git-shadow
#     copy. Worktree-local files are never deleted (no mirror).
MAIN_PLANS="$MAIN_DIR/.plans"
if [ ! -d "$MAIN_PLANS" ]; then
    echo "notice: main checkout has no .plans/; skipping" >&2
else
    WT_PLANS="$WORKTREE_DIR/.plans"
    mkdir -p "$WT_PLANS"
    COUNT=0
    for f in "$MAIN_PLANS"/*; do
        [ -f "$f" ] || continue
        cp -f "$f" "$WT_PLANS"/
        COUNT=$((COUNT + 1))
    done
    echo "synced .plans ($COUNT files from main)"
fi

# 5e. database — a fresh worktree has no SQLite DB, but the seeded backend/.env
#     sets DATABASE_URL, so sqlx::query! validates against it at compile time and
#     `cargo check` fails until ./setup.sh creates it. Run setup.sh once if absent.
DB_PATH="$WORKTREE_DIR/data/job_detective.db"
if [ ! -f "$DB_PATH" ]; then
    echo "database missing, running setup.sh (one-time, may take a few minutes)"
    if ! bash "$WORKTREE_DIR/setup.sh" < /dev/null; then
        echo "worktree seed FAILED: setup.sh exited non-zero — worktree is not buildable; re-run ./setup.sh manually for the full error" >&2
        exit 2
    fi
else
    echo "database present, skipping setup"
fi

# ── Step 6: summary ───────────────────────────────────────────────────────────
echo "worktree seed complete: $WORKTREE_DIR port $PORT"
