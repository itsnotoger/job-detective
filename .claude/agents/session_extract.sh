#!/bin/bash
set -euo pipefail

# Generic JSON string value extractor
# Advances past the marker, then scans char-by-char for the string value
extract_string_value() {
    local raw="$1"
    local marker="$2"
    [[ "$raw" != *"$marker"* ]] && return 1
    local after="${raw#*"${marker}"}"
    EXTRACTED_TEXT=""
    local i=0 len=${#after}
    while [ "$i" -lt "$len" ]; do
        local ch="${after:$i:1}"
        if [ "$ch" = "\\" ] && [ $((i+1)) -lt "$len" ]; then
            EXTRACTED_TEXT="${EXTRACTED_TEXT}\\"
            EXTRACTED_TEXT="${EXTRACTED_TEXT}${after:$((i+1)):1}"
            i=$((i+2))
        elif [ "$ch" = '"' ]; then
            break
        else
            EXTRACTED_TEXT="${EXTRACTED_TEXT}${ch}"
            i=$((i+1))
        fi
    done
    return 0
}

get_last_n_messages() {
    local N="${1:-10}"
    local session_file
    session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"
    [ -z "$session_file" ] || [ ! -f "$session_file" ] && return 1

    # Markers stored in variables to avoid nested-quote hell
    local ts_marker='"timestamp":"'
    local user_marker='"role":"user","content":"'
    local text_marker='"type":"text","text":"'
    local quote='"'

    # Take last 100 lines, grep for lines with text content patterns,
    # then take last N of those.
    tail -n 100 "$session_file" \
      | grep -E '"type":"text","text":|"role":"user","content":"' \
      | tail -n "$N" | while IFS= read -r line; do
        # Real assistant messages have "model":" — internal metadata does not
        if [[ "$line" != *"$user_marker"* ]] && [[ "$line" != *'"model":"'* ]]; then
            continue
        fi
        local ts="${line#*"$ts_marker"}"
        ts="${ts%%${quote}*}"

        if [[ "$line" == *"$user_marker"* ]]; then
            # User message: content is a plain string
            if extract_string_value "$line" "$user_marker"; then
                # Skip task-notification and similar internal Claude Code messages
                [[ "$EXTRACTED_TEXT" == *"<task-notification>"* || "$EXTRACTED_TEXT" == *"<task-id>"* || "$EXTRACTED_TEXT" == *"<local-command-caveat>"* || "$EXTRACTED_TEXT" == *"<command-name>"* ]] && continue
                printf '[%s] [user] %s\n---\n' "$ts" "$EXTRACTED_TEXT"
            else
                printf '[%s] [user] (no text)\n---\n' "$ts"
            fi
        else
            # Assistant message: content is [{"type":"text","text":"..."}]
            # Skip past the first "content":[ (usage), find the second
            local tmp="${line#*"content":\[}"
            local content_arr="${tmp#*"content":\[}"
            content_arr="${content_arr%%]*}"
            if extract_string_value "$content_arr" "$text_marker"; then
                printf '[%s] [assistant] %s\n---\n' "$ts" "$EXTRACTED_TEXT"
            else
                printf '[%s] [assistant] (no text)\n---\n' "$ts"
            fi
        fi
    done
}

# Signal that validation is running
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCK_FILE="$SCRIPT_DIR/../../backend/target/validation.lock"
mkdir -p "$(dirname "$LOCK_FILE")" 2>/dev/null || true
echo -n "0" > "$LOCK_FILE" 2>/dev/null || true

get_last_n_messages "$@"
