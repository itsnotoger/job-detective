#!/bin/bash
# One-shot test gate: a Validation pass must precede each integration test run.
# Invoked only by run_integration_tests.sh.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
LOCK_FILE="$BACKEND_DIR/target/validation.lock"

case "${1:-}" in
    preflight)
        if [ ! -f "$LOCK_FILE" ]; then
            echo "ERROR: run the Validation agent before proceeding to run tests (no file)" >&2
            exit 1
        fi
        if [ "$(tr -d '[:space:]' < "$LOCK_FILE")" = "1" ]; then
            echo "ERROR: run the Validation agent before proceeding to run tests" >&2
            exit 1
        fi
        ;;
    engage)
        echo "1" > "$LOCK_FILE"
        ;;
    *)
        echo "ERROR: gate.sh requires one of: preflight, engage" >&2
        exit 1
        ;;
esac
