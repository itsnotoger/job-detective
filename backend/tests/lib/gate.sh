#!/bin/bash
# Code-freshness gate: the test runner may proceed only while the code
# matches the state recorded at the time of the last Validation —
# reruns are free on unchanged code, any code change demands a fresh one.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
LOCK_FILE="$BACKEND_DIR/target/validation.lock"
source "$SCRIPT_DIR/codehash.sh"

case "${1:-}" in
    preflight)
        current="$(hash_code)"
        if [ ! -f "$LOCK_FILE" ]; then
            echo "ERROR: run the Validation agent before proceeding to run tests (no validation record)" >&2
            exit 1
        fi
        sealed="$(tr -d '[:space:]' < "$LOCK_FILE")"
        if [ "$sealed" != "$current" ]; then
            echo "ERROR: code changed since the last Validation — run the Validation agent before proceeding to run tests" >&2
            exit 1
        fi
        ;;
    *)
        echo "ERROR: gate.sh requires: preflight" >&2
        exit 1
        ;;
esac
