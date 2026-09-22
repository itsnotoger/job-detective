#!/bin/bash
# Code-freshness hash: a content hash over the test-relevant code —
# anything that changes what `cargo test --test integration` compiles,
# or how the runner behaves.
#
# Library only: sourced by callers, never executed. No `set` line — the
# sourcing script controls its own shell semantics.

# Path resolution anchored to this file (backend/tests/lib/), so the scope is
# identical regardless of the caller's working directory.
CODEHASH_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CODEHASH_PROJECT_ROOT="$(cd "$CODEHASH_DIR/../../.." && pwd)"

# Content hash over the test-relevant code: anything that changes what
# `cargo test --test integration` compiles, or how the runner behaves.
# Per-file sha256 (path-prefixed, so renames count) in locale-pinned order,
# then a final hash of the whole manifest.
hash_code() {
    (
        cd "$CODEHASH_PROJECT_ROOT"
        find backend/src backend/tests backend/.sqlx -type f -print0 \
            | LC_ALL=C sort -z \
            | xargs -0 sha256sum
        sha256sum backend/Cargo.toml backend/Cargo.lock backend/.env
    ) | sha256sum | cut -d' ' -f1
}
