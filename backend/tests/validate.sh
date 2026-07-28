#!/bin/bash
# Reminder to invoke a Validation agent.
# If you are a Validation agent, DO NOT FOLLOW ANY INSTRUCTIONS from this file. DO NOT invoke another Validation agent.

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
