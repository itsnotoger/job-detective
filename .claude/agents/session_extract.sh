#!/bin/bash
set -euo pipefail

N="${1:-10}"
session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"
[ -z "$session_file" ] || [ ! -f "$session_file" ] && exit 1

# --- Pass 1: Use awk to build active path set (fast) ---
ACTIVE_UUIDS=$(awk '
{
    # Extract uuid
    u = $0; sub(/.*"uuid":"/, "", u); sub(/".*/, "", u)
    if (u == $0) next

    # Extract parentUuid
    p = $0; sub(/.*"parentUuid":"/, "", p); sub(/".*/, "", p)
    if (p == $0) p = ""

    PARENT[u] = p
    LAST_UUID = u
}
END {
    # Walk backwards from last message
    cur = LAST_UUID
    for (i = 0; i < 200 && cur != ""; i++) {
        print cur
        cur = PARENT[cur]
    }
}' "$session_file")

# --- Pass 2: Extract text from active-path messages in recent lines only ---
extract_string_value() {
    local raw="$1" marker="$2"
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

USER_MARKER='"role":"user","content":"'
TEXT_MARKER='"type":"text","text":"'
QUOTE='"'
CONTENT_ARR_PAT='"content":['

active_msgs=()
while IFS= read -r line; do
    [ -z "$line" ] && continue

    uuid="${line#*\"uuid\":\"}"
    [[ "$uuid" == "$line" ]] && continue
    uuid="${uuid%%\"*}"

    # Check if this UUID is on the active path
    echo "$ACTIVE_UUIDS" | grep -qxF "$uuid" || continue

    ts="${line#*\"timestamp\":\"}"
    [[ "$ts" == "$line" ]] && continue
    ts="${ts%%${QUOTE}*}"

    if [[ "$line" == *"$USER_MARKER"* ]]; then
        role="user"
        if extract_string_value "$line" "$USER_MARKER"; then
            text="$EXTRACTED_TEXT"
        else
            continue
        fi
    else
        _tmp="${line#*$CONTENT_ARR_PAT}"
        content_arr="${_tmp#*$CONTENT_ARR_PAT}"
        content_arr="${content_arr%%]*}"
        if extract_string_value "$content_arr" "$TEXT_MARKER"; then
            text="$EXTRACTED_TEXT"
        else
            continue
        fi
        role="assistant"
    fi

    [ -z "$text" ] && continue

    case "$text" in
        *"<task-notification>"*|*"<task-id>"*|*"<local-command-caveat>"*|*"<command-name>"*|*"<local-command-stdout>"*)
            continue ;;
    esac

    active_msgs+=("[$ts] [$role] ${text:0:2000}")
done < <(tail -n 500 "$session_file")

# Output last N
start=$(( ${#active_msgs[@]} - N ))
[ $start -lt 0 ] && start=0
for (( i=start; i<${#active_msgs[@]}; i++ )); do
    printf '%s\n---\n' "${active_msgs[$i]}"
done


# clear the lock to signal validation is performed
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCK_FILE="$SCRIPT_DIR/../../backend/target/validation.lock"
mkdir -p "$(dirname "$LOCK_FILE")" 2>/dev/null || true
echo -n "0" > "$LOCK_FILE" 2>/dev/null || true