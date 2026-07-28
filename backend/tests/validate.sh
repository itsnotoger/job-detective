#!/bin/bash
# Pre-test validation: forces a "check your homework" reflection before tests.
#
# Purpose: agents forget the initial plan after a few "implement > test > fix" loops.
#
# Usage: run this script BEFORE running tests.
#   ./backend/tests/validate.sh
#
# Exit code: 0 always — this is a reflection aid, not a gate.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BACKEND_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
LOCK_FILE="$BACKEND_DIR/target/validation.lock"

mkdir -p "$BACKEND_DIR/target"
echo "0" > "$LOCK_FILE"

echo "Immediately invoke the validation agent before proceeding:"
echo "  Agent(prompt='Plan: <full-path>  (or 'Objective: ...')', subagent_type='Validation')"
echo ""
echo "Invoking the agent directly supersedes the need to call this script."

exit 0
