#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCK_FILE="$SCRIPT_DIR/../../backend/target/validation.lock"
mkdir -p "$(dirname "$LOCK_FILE")" 2>/dev/null || true
echo -n "0" > "$LOCK_FILE" 2>/dev/null || true

N="${1:-10}"
session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"

if [ -z "$session_file" ] || [ ! -f "$session_file" ]; then
    echo "ERROR: Session file not found for CLAUDE_CODE_SESSION_ID=$CLAUDE_CODE_SESSION_ID" >&2
    exit 1
fi

# Single-pass awk: build parent map, walk active path, extract text — all in one run.
# This avoids race conditions where the session file changes between passes.
output=$(awk -v N="$N" '
function is_valid_uuid(s) { return (length(s) == 36 && s ~ /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/) }

function extract_text_value(line, start_pos,    tline, cpos, ci, ch, result) {
    # start_pos points to the opening " of a string value.
    # Keep escape sequences as literal two-char strings (\n, \t) instead of
    # decoding them — actual newlines/tabs break line-based tools like tail.
    tline = substr(line, start_pos)
    if (substr(tline, 1, 1) != "\"") return ""
    tline = substr(tline, 2)
    result = ""
    cpos = index(tline, "\"")
    if (cpos == 0) return ""
    for (ci = 1; ci < cpos && ci <= length(tline); ci++) {
        ch = substr(tline, ci, 1)
        if (ch == "\\") { result = result substr(tline, ci, 2); ci++ }
        else result = result ch
    }
    return result
}

function extract_string_content(rest,    text_val, i, c, nc, result) {
    # rest starts after "content": — skip opening quote, unescape and return string value.
    # Keep \n and \t as literal two-char strings to avoid breaking line-based tools.
    if (substr(rest, 1, 1) != "\"") return ""
    rest = substr(rest, 2)
    result = ""
    for (i = 1; i <= length(rest); i++) {
        c = substr(rest, i, 1)
        if (c == "\\") {
            i++; nc = substr(rest, i, 1)
            if (nc == "\\") result = result "\\\\"
            else if (nc == "\"") result = result "\\\""
            else result = result "\\" nc
        } else if (c == "\"") break
        else result = result c
    }
    return result
}

function has_script_content(line,    tpos, rest, xpos, val_start, rest2, first100) {
    if (index(line, "\"role\":\"assistant\"") == 0) return 0
    tpos = index(line, "\"type\":\"text\"")
    if (tpos == 0) return 0
    rest = substr(line, tpos + 14)
    xpos = index(rest, "\"text\":")
    if (xpos == 0) return 0
    val_start = xpos + 7; rest2 = substr(rest, val_start)
    if (substr(rest2, 1, 1) != "\"") return 0
    rest2 = substr(rest2, 2)
    first100 = substr(rest2, 1, 100)
    if (first100 ~ /^#!/) return 1
    if (first100 ~ /cat > \/tmp\//) return 1
    if (first100 ~ /bash \/\tmp\//) return 1
    return 0
}

function should_include(line,    u, has_text) {
    # Skip tool_use_result messages (have stdout/stderr at top level)
    if (index(line, "\"toolUseResult\":") > 0) return 0

    # Extract and validate uuid
    u = line
    if (sub(/.*"uuid":"/, "", u) == 0) return 0
    sub(/".*/, "", u)
    if (!is_valid_uuid(u)) return 0

    # Skip thinking-only assistant messages (no extractable text content)
    if (index(line, "\"role\":\"assistant\"") > 0 && index(line, "\"type\":\"thinking\"") > 0) {
        has_text = index(line, "\"type\":\"text\"")
        if (has_text == 0 || index(line, "\"name\":\"Bash\"") > 0) return 0
    }

    # Skip tool_use / Bash messages
    if (index(line, "\"type\":\"tool_use\"") > 0) return 0
    if (index(line, "\"name\":\"Bash\"") > 0) return 0

    # Skip assistant messages with script-like content (debug artifacts)
    if (has_script_content(line)) return 0

    # Skip Claude Code internal XML artifacts (task notifications, commands, etc.)
    if (index(line, "<task-notification>") > 0) return 0
    if (index(line, "<task-id>") > 0) return 0
    if (index(line, "<local-command-caveat>") > 0) return 0
    if (index(line, "<command-name>") > 0) return 0
    if (index(line, "<local-command-stdout>") > 0) return 0

    return 1
}

function extract_user_text(line, ts,    cpos, rest, first_char, tpos2, tr_pos, after_tr, c2pos, after_c, fc2, text_val, i, c, nc) {
    cpos = index(line, "\"content\":")
    if (cpos == 0) return ""

    rest = substr(line, cpos + 10)
    first_char = substr(rest, 1, 1)

    if (first_char == "[") {
        # Array format: look for "type":"text" or "type":"tool_result"
        tpos2 = index(rest, "\"type\":\"text\"")
        if (tpos2 > 0) {
            return extract_text_value(line, cpos + 10 + tpos2 - 1)
        }

        # Try tool_result
        tr_pos = index(rest, "\"type\":\"tool_result\"")
        if (tr_pos > 0) {
            after_tr = substr(rest, tr_pos)
            c2pos = index(after_tr, "\"content\":")
            if (c2pos > 0) {
                after_c = substr(after_tr, c2pos + 10)
                fc2 = substr(after_c, 1, 1)
                if (fc2 == "\"") return extract_string_content(after_c)
                # Array content in tool_result — skip for now
            }
        }
    } else if (first_char == "\"") {
        return extract_string_content(rest)
    }
    return ""
}

# Main block: read entire file, store lines, build parent map
{
    line = $0
    if (line == "") next

    # Store line for second pass
    all_lines[NR] = line

    # Extract uuid
    u = line
    if (sub(/.*"uuid":"/, "", u) == 0) next
    sub(/".*/, "", u)
    if (!is_valid_uuid(u)) next

    # Store uuid for this line number
    line_uuid[NR] = u

    # Extract parentUuid — always store for ALL valid UUIDs
    p = line
    if ($0 ~ /"parentUuid":null/) {
        PARENT[u] = ""
    } else {
        tmp2 = line
        if (sub(/.*"parentUuid":"/, "", tmp2) == 0) {
            PARENT[u] = ""
        } else {
            sub(/".*/, "", tmp2)
            if (!is_valid_uuid(tmp2)) PARENT[u] = ""
            else PARENT[u] = tmp2
        }
    }

    # Track which messages should be included in output
    if (should_include(line)) {
        IS_VALID[u] = 1
    }

    LAST_UUID = u
}

END {
    # Walk parent chain from last message to build active set
    cur = LAST_UUID; steps = 0
    while (steps < 200 && cur != "" && is_valid_uuid(cur)) {
        if (!(cur in IS_VALID)) {
            cur = PARENT[cur]
            steps++
            continue
        }
        ACTIVE[cur] = 1
        next_p = PARENT[cur]
        if (next_p == "" || !is_valid_uuid(next_p)) break
        cur = next_p; steps++
    }

    # Second pass: extract messages from active path lines
    user_count = 0; assistant_count = 0
    for (nr = 1; nr <= NR; nr++) {
        if (!(nr in line_uuid)) continue
        u = line_uuid[nr]
        if (!(u in ACTIVE)) continue

        line = all_lines[nr]

        # Extract timestamp
        ts = line
        if (sub(/.*"timestamp":"/, "", ts) == 0) continue
        sub(/".*/, "", ts)

        # Check for user message: "type":"user","message":{"role":"user","content":...}
        has_type_user = index(line, "\"type\":\"user\"")
        has_role_user = index(line, "\"role\":\"user\"")

        if (has_type_user > 0 && has_role_user > 0) {
            text_val = extract_user_text(line, ts)
            if (text_val != "") {
                printf "[%s] [user] %s\n", ts, substr(text_val, 1, 2000)
                user_count++
            }
        }

        # Check for assistant message with text content
        has_assistant = index(line, "\"role\":\"assistant\"")
        if (has_assistant == 0) continue

        tpos = index(line, "\"type\":\"text\"")
        if (tpos == 0) continue

        # Navigate past "type":"text" to find the actual text value
        rest_after_type = substr(line, tpos + 14)
        xpos = index(rest_after_type, "\"text\":")
        if (xpos == 0) continue
        text_val = extract_text_value(line, tpos + 14 + xpos + 6)
        if (text_val != "") {
            printf "[%s] [assistant] %s\n", ts, substr(text_val, 1, 2000)
            assistant_count++
        }
    }
}' "$session_file" | tail -n "$N")

if [ -z "$output" ]; then
    echo "(no messages found in active path)" >&2
fi

echo "$output" | awk 'BEGIN{first=1} {if(!first) print "---"; print; first=0}'
