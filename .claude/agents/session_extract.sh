#!/bin/bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LOCK_FILE="$SCRIPT_DIR/../../backend/target/validation.lock"
CODEHASH="$SCRIPT_DIR/../../backend/tests/lib/codehash.sh"
mkdir -p "$(dirname "$LOCK_FILE")"
source "$CODEHASH"
hash_code > "$LOCK_FILE"

N=10
MAXCHARS=3000
REASONING=0
AGENT_ID=""
while [ $# -gt 0 ]; do
    case "$1" in
        --agent)
            if [ $# -lt 2 ] || [ -z "$2" ]; then
                echo "ERROR: --agent requires a non-empty agent id" >&2
                exit 1
            fi
            AGENT_ID="$2"
            shift
            ;;
        --uncapped)
            MAXCHARS=0
            ;;
        --reasoning)
            REASONING=1
            ;;
        --help|-h)
            echo "Usage: $0 [N] [--uncapped] [--reasoning] [--agent AGENT_ID]"
            echo "  N          number of trailing messages to show (default 10); [Tool use] marker lines are not counted"
            echo "  --uncapped emit full message text (no per-message character cap)"
            echo "  --reasoning include assistant reasoning blocks as [assistant|reasoning] lines (caution: can be very large)"
            echo "  --agent AGENT_ID  extract a subagent transcript (agent-<AGENT_ID>.jsonl)"
            exit 0
            ;;
        --list|-l)
            echo "ERROR: unknown option: $1; did you mean to call find_caller_agent.sh?" >&2
            exit 1
            ;;
        -*)
            echo "ERROR: unknown option: $1" >&2
            exit 1
            ;;
        *)
            N="$1"
            ;;
    esac
    shift
done

# --reasoning and --uncapped are mutually exclusive: reasoning blocks are very
# long, and an uncapped reasoning line would blow the validator's context limit.
if [ "$REASONING" -eq 1 ] && [ "$MAXCHARS" -eq 0 ]; then
    echo "ERROR: --reasoning and --uncapped cannot be combined" >&2
    exit 1
fi

# Locate the transcript: agent mode branches only this step — the agent id is
# the locator (subagent transcripts live under the parent session dir, so no
# CLAUDE_CODE_SESSION_ID or project-slug computation is needed). Everything
# downstream (awk passes, joining) is shared unchanged.
if [ -n "$AGENT_ID" ]; then
    session_file="$(find "$HOME/.claude" -type f -name "agent-${AGENT_ID}.jsonl" | head -1)"
    not_found_msg="ERROR: Agent transcript not found for AGENT_ID=$AGENT_ID"
else
    session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"
    not_found_msg="ERROR: Session file not found for CLAUDE_CODE_SESSION_ID=$CLAUDE_CODE_SESSION_ID"
fi

if [ -z "$session_file" ] || [ ! -f "$session_file" ]; then
    echo "$not_found_msg" >&2
    exit 1
fi

# Two-pass awk design:
# Pass 1 (full file): collect every extractable message UUID, including
#   messages across compaction boundaries in deep-rewind history.
# Pass 2 (full file): build the parent / logicalParent map and store lines
#   for the collected UUIDs, then walk the active path back to the root —
#   following logicalParentUuid across compact boundaries — and emit it.

UUIDS_FILE=$(mktemp)
trap 'rm -f "$UUIDS_FILE"' EXIT

# JSON field patterns — used in both passes to avoid repeating escaped quotes.
# Each is a raw substring that index() searches for in a line.
JSON_TYPE_USER='"type":"user"'
JSON_ROLE_USER='"role":"user"'
JSON_ROLE_ASSISTANT='"role":"assistant"'
JSON_TYPE_TEXT='"type":"text"'
JSON_TYPE_THINKING='"type":"thinking"'
JSON_TYPE_TOOL_USE='"type":"tool_use"'
JSON_TYPE_TOOL_RESULT='"type":"tool_result"'
JSON_TEXT_KEY='"text":'
JSON_THINKING_KEY='"thinking":'
JSON_NAME_BASH='"name":"Bash"'
JSON_CONTENT='"content":'
JSON_UUID='"uuid":"'
JSON_TIMESTAMP='"timestamp":"'
JSON_PARENT_NULL='"parentUuid":null'
JSON_LOGICAL_PARENT='"logicalParentUuid":"'
JSON_TOOL_USE_RESULT='"toolUseResult":'

# Pass 1: collect valid message UUIDs from the full file
awk \
    -v JSON_TYPE_USER="$JSON_TYPE_USER" \
    -v JSON_ROLE_USER="$JSON_ROLE_USER" \
    -v JSON_ROLE_ASSISTANT="$JSON_ROLE_ASSISTANT" \
    -v JSON_TYPE_TEXT="$JSON_TYPE_TEXT" \
    -v JSON_TYPE_THINKING="$JSON_TYPE_THINKING" \
    -v JSON_TYPE_TOOL_USE="$JSON_TYPE_TOOL_USE" \
    -v JSON_TYPE_TOOL_RESULT="$JSON_TYPE_TOOL_RESULT" \
    -v JSON_TEXT_KEY="$JSON_TEXT_KEY" \
    -v JSON_NAME_BASH="$JSON_NAME_BASH" \
    -v JSON_UUID="$JSON_UUID" \
    -v JSON_TOOL_USE_RESULT="$JSON_TOOL_USE_RESULT" \
    -v REASONING="$REASONING" '
function is_valid_uuid(s) { return (length(s) == 36 && s ~ /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/) }

function has_script_content(line,    tpos, rest, xpos, val_start, rest2, first100) {
    if (index(line, JSON_ROLE_ASSISTANT) == 0) return 0
    tpos = index(line, JSON_TYPE_TEXT)
    if (tpos == 0) return 0
    rest = substr(line, tpos + length(JSON_TYPE_TEXT))
    xpos = index(rest, JSON_TEXT_KEY)
    if (xpos == 0) return 0
    val_start = xpos + length(JSON_TEXT_KEY); rest2 = substr(rest, val_start)
    if (substr(rest2, 1, 1) != "\"") return 0
    rest2 = substr(rest2, 2)
    first100 = substr(rest2, 1, 100)
    if (first100 ~ /^#!/) return 1
    if (index(first100, "cat > /tmp/") > 0) return 1
    if (index(first100, "bash /tmp/") > 0) return 1
    return 0
}

{
    line = $0
    if (line == "") next

    # Only process conversation messages (user or assistant types).
    # This excludes system, mode, last-prompt, and other metadata lines.
    is_user = (index(line, JSON_TYPE_USER) > 0 && index(line, JSON_ROLE_USER) > 0)
    is_assistant = index(line, JSON_ROLE_ASSISTANT) > 0
    if (!is_user && !is_assistant) next

    # Collect assistant tool_use messages too — Pass 2 emits a bare
    # "[Tool use]" marker line for them (the call itself is not shown).

    # Skip user tool_result messages (command outputs, file notifications — have
    # "toolUseResult" at top level; these are terminal artifacts, not conversation)
    if (index(line, JSON_TOOL_USE_RESULT) > 0) next

    # Extract and validate uuid using index()+substr() instead of sub() with
    # regex literals, since awk regex patterns cannot interpolate -v variables.
    u = line
    p = index(u, JSON_UUID)
    if (p == 0) next
    u = substr(u, p + length(JSON_UUID))
    cpos = index(u, "\"")
    if (cpos == 0) next
    u = substr(u, 1, cpos - 1)
    if (!is_valid_uuid(u)) next

    # Skip thinking-only assistant messages (no extractable text content) —
    # only when --reasoning is absent; with the flag they are extractable as
    # [assistant|reasoning] lines. The JSON_NAME_BASH check catches
    # Bash-thinking-only messages that have no text type at all.
    if (REASONING == 0 && index(line, JSON_ROLE_ASSISTANT) > 0 && index(line, JSON_TYPE_THINKING) > 0) {
        has_text = index(line, JSON_TYPE_TEXT)
        if (has_text == 0 || index(line, JSON_NAME_BASH) > 0) next
    }

    # Skip assistant messages with script-like content (debug artifacts)
    if (has_script_content(line)) next

    # Skip Claude Code internal XML artifacts (task notifications, commands, etc.)
    if (index(line, "<task-notification>") > 0) next
    if (index(line, "<task-id>") > 0) next
    if (index(line, "<local-command-caveat>") > 0) next
    if (index(line, "<command-name>") > 0) next
    if (index(line, "<local-command-stdout>") > 0) next

    print u
}' "$session_file" > "$UUIDS_FILE"

# Pass 2: read full file, build parent map and store lines only for collected UUIDs
output=$(awk \
    -v N="$N" \
    -v MAXCHARS="$MAXCHARS" \
    -v uuids_file="$UUIDS_FILE" \
    -v JSON_TYPE_USER="$JSON_TYPE_USER" \
    -v JSON_ROLE_USER="$JSON_ROLE_USER" \
    -v JSON_ROLE_ASSISTANT="$JSON_ROLE_ASSISTANT" \
    -v JSON_TYPE_TEXT="$JSON_TYPE_TEXT" \
    -v JSON_TYPE_THINKING="$JSON_TYPE_THINKING" \
    -v JSON_CONTENT="$JSON_CONTENT" \
    -v JSON_TYPE_TOOL_RESULT="$JSON_TYPE_TOOL_RESULT" \
    -v JSON_TEXT_KEY="$JSON_TEXT_KEY" \
    -v JSON_THINKING_KEY="$JSON_THINKING_KEY" \
    -v JSON_TYPE_TOOL_USE="$JSON_TYPE_TOOL_USE" \
    -v JSON_UUID="$JSON_UUID" \
    -v JSON_TIMESTAMP="$JSON_TIMESTAMP" \
    -v JSON_PARENT_NULL="$JSON_PARENT_NULL" \
    -v JSON_LOGICAL_PARENT="$JSON_LOGICAL_PARENT" \
    -v REASONING="$REASONING" '
function is_valid_uuid(s) { return (length(s) == 36 && s ~ /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/) }

function extract_text_value(line, start_pos,    tline, ci, ch, result) {
    # start_pos points to the opening " of a string value.
    # Keep escape sequences as literal two-char strings (\n, \t, \") instead of
    # decoding them — actual newlines/tabs break line-based tools like tail, and
    # a decoded quote would be ambiguous. The value ends at the first " that is
    # NOT preceded by a backslash, so an escaped quote (\") inside the content
    # does not truncate it.
    tline = substr(line, start_pos)
    if (substr(tline, 1, 1) != "\"") return ""
    tline = substr(tline, 2)
    result = ""
    for (ci = 1; ci <= length(tline); ci++) {
        ch = substr(tline, ci, 1)
        if (ch == "\\") { result = result substr(tline, ci, 2); ci++ }
        else if (ch == "\"") break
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

function extract_user_text(line, ts,    cpos, rest, first_char, tpos2, tr_pos, after_tr, c2pos, after_c, fc2, text_val, i, c, nc) {
    cpos = index(line, JSON_CONTENT)
    if (cpos == 0) return ""

    rest = substr(line, cpos + 10)
    first_char = substr(rest, 1, 1)

    if (first_char == "[") {
        # Array format: look for "type":"text" or "type":"tool_result"
        tpos2 = index(rest, JSON_TYPE_TEXT)
        if (tpos2 > 0) {
            # Navigate past "type":"text" to find the actual text value.
            after_type = substr(rest, tpos2 + length(JSON_TYPE_TEXT))
            xpos = index(after_type, JSON_TEXT_KEY)
            if (xpos == 0) return ""
            return extract_text_value(line, cpos + 10 + tpos2 - 1 + length(JSON_TYPE_TEXT) + xpos + length(JSON_TEXT_KEY) - 1)
        }

        # Try tool_result
        tr_pos = index(rest, JSON_TYPE_TOOL_RESULT)
        if (tr_pos > 0) {
            after_tr = substr(rest, tr_pos)
            c2pos = index(after_tr, JSON_CONTENT)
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

function cap_text(t, is_reasoning,    half) {
    # Bound emitted message text to MAXCHARS when set (> 0). When the text
    # exceeds the cap, cut the MIDDLE and join with a visible marker so the
    # cut is obvious rather than silent: first half + marker + last half.
    # A middle cut preserves both setup and conclusion (end-truncation would
    # drop the conclusion). MAXCHARS == 0 (--uncapped) emits in full.
    # Reasoning lines get a bare marker (no --uncapped hint): --reasoning is
    # mutually exclusive with --uncapped, so the hint would be false.
    if (MAXCHARS > 0 && length(t) > MAXCHARS) {
        half = int(MAXCHARS / 2)
        if (is_reasoning) {
            return substr(t, 1, half) " ... [middle truncated] ... " substr(t, length(t) - half + 1)
        }
        return substr(t, 1, half) " ... [middle truncated; use --uncapped for full text] ... " substr(t, length(t) - half + 1)
    }
    return t
}

# Flush the pending coalesced tool-use marker (if any) as one emitted line.
# Consecutive markers (no message line between them) collapse into a single
# line carrying the timestamp of the FIRST marker and an xN count suffix;
# a single call stays bare (never xN with N=1).
function flush_marker(    suffix) {
    if (pend_count == 0) return
    if (pend_count > 1) suffix = " x" pend_count
    else suffix = ""
    out_line[++nout] = sprintf("[%s] [Tool use]%s", pend_ts, suffix)
    out_marker[nout] = 1
    pend_count = 0
}

# Effective parent of a node: follow parentUuid first; when that is
# null/invalid (the case at every compact_boundary, which re-roots the
# physical chain) fall back to logicalParentUuid to continue across the
# compaction. Returns "" only at a true root (no physical or logical parent).
function eff_parent(u,    p, lp) {
    p = PARENT[u]
    if (is_valid_uuid(p)) return p
    lp = LOGICALPARENT[u]
    if (is_valid_uuid(lp)) return lp
    return ""
}

# Load collected UUIDs from Pass 1
BEGIN {
    while ((getline uuid_line < uuids_file) > 0) {
        COLLECTED[uuid_line] = 1
    }
    close(uuids_file)
}

# Main block: read full file, build parent map and store lines only for collected UUIDs
{
    line = $0
    if (line == "") next

    # Extract uuid using index()+substr() (awk regex patterns cannot interpolate -v vars).
    u = line
    p = index(u, JSON_UUID)
    if (p == 0) next
    u = substr(u, p + length(JSON_UUID))
    cpos = index(u, "\"")
    if (cpos == 0) next
    u = substr(u, 1, cpos - 1)
    if (!is_valid_uuid(u)) next

    # Store parentUuid for ALL valid UUID lines — needed so the parent chain
    # walk can traverse through non-collected nodes (THINKING_ONLY, etc.) to
    # reach real conversation messages. This must happen before the COLLECTED
    # check below which skips non-conversation messages entirely.
    if ($0 ~ JSON_PARENT_NULL) {
        PARENT[u] = ""
    } else {
        # Extract parentUuid value using index()+substr() (consistent with rest of script).
        ppos = index(line, "\"parentUuid\":\"")
        if (ppos == 0) {
            PARENT[u] = ""
        } else {
            tmp2 = substr(line, ppos + length("\"parentUuid\":\""))
            cpos = index(tmp2, "\"")
            if (cpos == 0 || !is_valid_uuid(substr(tmp2, 1, cpos - 1))) {
                PARENT[u] = ""
            } else {
                PARENT[u] = substr(tmp2, 1, cpos - 1)
            }
        }
    }

    # logicalParentUuid appears only on compact_boundary lines. At every
    # compact_boundary, parentUuid is nulled (the physical chain re-roots), so
    # logicalParentUuid is the ONLY link back across the compaction into
    # pre-compaction history. Store it for all valid-UUID lines so the active
    # path walk can traverse through boundaries.
    lpos = index(line, JSON_LOGICAL_PARENT)
    if (lpos == 0) {
        LOGICALPARENT[u] = ""
    } else {
        ltmp = substr(line, lpos + length(JSON_LOGICAL_PARENT))
        lcpos = index(ltmp, "\"")
        if (lcpos == 0 || !is_valid_uuid(substr(ltmp, 1, lcpos - 1))) {
            LOGICALPARENT[u] = ""
        } else {
            LOGICALPARENT[u] = substr(ltmp, 1, lcpos - 1)
        }
    }

    # Track last UUID seen in the file for active path detection — must be
    # done BEFORE the COLLECTED check so system messages (e.g., away_summary)
    # at the end of the file are captured as the starting point.
    LAST_SEEN = u

    # Only process UUIDs collected in Pass 1
    if (!(u in COLLECTED)) next

    # Skip thinking-only assistant messages (without --reasoning) — not
    # extractable, and their presence breaks the parent chain walk when
    # parents were filtered by Pass 1 (e.g., tool_result user messages).
    # Store parent info so the walk can skip over them to reach real
    # conversation nodes. With --reasoning they are extractable.
    is_thinking_only = 0
    if (REASONING == 0 && \
        index(line, JSON_ROLE_ASSISTANT) > 0 && \
        index(line, JSON_TYPE_THINKING) > 0 && \
        index(line, JSON_TYPE_TEXT) == 0) {
        is_thinking_only = 1
    }

    # Store line for extraction later (only extractable messages)
    if (!is_thinking_only) {
        all_lines[NR] = line
        line_uuid[NR] = u
    }

    # Track which messages should be included in output (skip thinking-only)
    if (!is_thinking_only) {
        IS_VALID[u] = 1
    }

}

END {
    # Walk the active path backward from the last seen UUID (may be a system
    # msg), marking every extractable (IS_VALID) node ACTIVE. Follows
    # logicalParentUuid across compact boundaries via eff_parent, so the walk
    # traverses into pre-compaction history instead of stopping at the first
    # compaction summary. The cap guards against accidental cycles; real
    # session files are acyclic.
    cur = LAST_SEEN; steps = 0
    while (steps < 100000 && cur != "" && is_valid_uuid(cur)) {
        if (cur in IS_VALID) ACTIVE[cur] = 1
        cur = eff_parent(cur)
        steps++
    }

    # Extract messages from active path lines, collecting emitted lines in
    # arrays (out_line[i] with is-marker flag out_marker[i]). A message line
    # first flushes any pending coalesced tool marker; consecutive markers
    # accumulate in pend_ts/pend_count and flush at the next message or end.
    user_count = 0; assistant_count = 0
    nout = 0; pend_count = 0
    for (nr = 1; nr <= NR; nr++) {
        if (!(nr in line_uuid)) continue
        u = line_uuid[nr]
        if (!(u in ACTIVE)) continue

        line = all_lines[nr]

        # Extract timestamp using index()+substr() (awk regex patterns cannot interpolate -v vars).
        ts = line
        p = index(ts, JSON_TIMESTAMP)
        if (p == 0) continue
        ts = substr(ts, p + length(JSON_TIMESTAMP))
        cpos = index(ts, "\"")
        if (cpos == 0) continue
        ts = substr(ts, 1, cpos - 1)

        # Check for user message: "type":"user","message":{"role":"user","content":...}
        has_type_user = index(line, JSON_TYPE_USER)
        has_role_user = index(line, JSON_ROLE_USER)

        if (has_type_user > 0 && has_role_user > 0) {
            text_val = extract_user_text(line, ts)
            if (text_val != "") {
                flush_marker()
                out_line[++nout] = sprintf("[%s] [user] %s", ts, cap_text(text_val, 0))
                out_marker[nout] = 0
                user_count++
            }
        }

        # Check for assistant message
        has_assistant = index(line, JSON_ROLE_ASSISTANT)
        if (has_assistant == 0) continue

        emitted = 0

        # Thinking block (with --reasoning only): first "type":"thinking" in
        # the line, then the first "thinking": key after it. Nested quoted
        # JSON inside string values is escaped (\") in the file, so the
        # first-occurrence scans below cannot false-match on value content.
        if (REASONING > 0) {
            hpos = index(line, JSON_TYPE_THINKING)
            if (hpos > 0) {
                rest_after_thinking = substr(line, hpos + length(JSON_TYPE_THINKING))
                hkey = index(rest_after_thinking, JSON_THINKING_KEY)
                if (hkey > 0) {
                    thinking_val = extract_text_value(line, hpos + length(JSON_TYPE_THINKING) + hkey + length(JSON_THINKING_KEY) - 1)
                    if (thinking_val != "") {
                        flush_marker()
                        out_line[++nout] = sprintf("[%s] [assistant|reasoning] %s", ts, cap_text(thinking_val, 1))
                        out_marker[nout] = 0
                        emitted = 1
                    }
                }
            }
        }

        # Text block
        tpos = index(line, JSON_TYPE_TEXT)
        if (tpos > 0) {
            # Navigate past "type":"text" to find the actual text value.
            # The position must point to the opening quote of the text content,
            # so we subtract 1 from the key length (length(JSON_TEXT_KEY) = 7
            # for '"text":' but we need to land on the quote at xpos).
            rest_after_type = substr(line, tpos + length(JSON_TYPE_TEXT))
            xpos = index(rest_after_type, JSON_TEXT_KEY)
            if (xpos > 0) {
                text_val = extract_text_value(line, tpos + length(JSON_TYPE_TEXT) + xpos + length(JSON_TEXT_KEY) - 1)
                if (text_val != "") {
                    flush_marker()
                    out_line[++nout] = sprintf("[%s] [assistant] %s", ts, cap_text(text_val, 0))
                    out_marker[nout] = 0
                    assistant_count++
                }
            }
        }

        # Tool use marker (always on): the call itself is not shown.
        # Consecutive markers coalesce into the pending marker (flushed at
        # the next message line or at the end).
        if (index(line, JSON_TYPE_TOOL_USE) > 0) {
            if (pend_count == 0) { pend_ts = ts; pend_count = 1 }
            else pend_count++
            emitted = 1
        }

        if (!emitted) continue
    }
    flush_marker()

    # N counts MESSAGES only (user / assistant text / reasoning lines);
    # marker lines are free. Count non-marker lines back from the end until
    # N is reached (or the start). If the line immediately before the first
    # selected line is a marker, extend the start to include it (keeps the
    # reply attached to its [Tool use] xN prefix). Fewer than N messages
    # total emits everything, including all marker lines.
    start = 1
    msg = 0
    for (i = nout; i >= 1 && msg < N; i--) {
        if (out_marker[i] == 0) { msg++; start = i }
    }
    if (start > 1 && out_marker[start - 1] == 1) start--
    for (i = start; i <= nout; i++) print out_line[i]
}' "$session_file")

if [ -z "$output" ]; then
    echo "(no messages found in active path)" >&2
fi

echo "$output" | awk 'BEGIN{first=1} {if(!first) print "---"; print; first=0}'
