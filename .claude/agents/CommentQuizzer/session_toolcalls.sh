#!/bin/bash
# session_toolcalls.sh — extract ALL tool calls (name + input) from a
# transcript, in order. No tool results, no text, no reasoning.
#
# Purpose: a behavioral audit trail — which files were Read, what was run in
# Bash, what was Grepped — e.g. to confirm a blind subagent only touched the
# file it was handed.
#
# Usage:
#   .claude/agents/CommentQuizzer/session_toolcalls.sh --agent <AGENT_ID> [--tail N] [--uncapped] [--show-edits]
#
#   --agent AGENT_ID  (required) subagent id; locates agent-<AGENT_ID>.jsonl
#                     under any project dir
#   --tail N          only the last N tool calls
#   --uncapped        emit full input JSON (no per-input character cap)
#   --show-edits      also emit Edit calls (filtered by default — they carry no
#                     read, so they are not a cheat vector, but their
#                     old/new_string payloads are the bulk of the log)
#
# Output: one line per tool call — `[timestamp] <ToolName> <input-json>`.
# A single transcript line can carry several tool_use blocks (parallel calls);
# each is emitted, except Edit calls, which are filtered by default (opt back
# in with --show-edits). Each input is capped (default 500 chars, middle cut
# with a visible marker) so a large write does not flood the auditor's context;
# --uncapped emits in full.

set -euo pipefail

AGENT_ID=""
TAIL=""
MAXCHARS=500
SHOW_EDITS=0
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
        --tail)
            if [ $# -lt 2 ] || [ -z "$2" ]; then
                echo "ERROR: --tail requires a count" >&2
                exit 1
            fi
            TAIL="$2"
            shift
            ;;
        --uncapped)
            MAXCHARS=0
            ;;
        --show-edits)
            SHOW_EDITS=1
            ;;
        --help|-h)
            echo "Usage: $0 --agent AGENT_ID [--tail N] [--uncapped] [--show-edits]"
            echo "  --agent AGENT_ID  (required) subagent transcript (agent-<AGENT_ID>.jsonl)"
            echo "  --tail N          only the last N tool calls (default: all)"
            echo "  --uncapped        emit full input JSON (no per-input character cap)"
            echo "  --show-edits      also emit Edit calls (filtered by default)"
            exit 0
            ;;
        -*)
            echo "ERROR: unknown option: $1" >&2
            exit 1
            ;;
    esac
    shift
done

[ -n "$AGENT_ID" ] || { echo "ERROR: --agent AGENT_ID is required" >&2; exit 1; }

# Locate the subagent transcript (agent-<id>.jsonl) under any project dir.
session_file="$(find "$HOME/.claude" -type f -name "agent-${AGENT_ID}.jsonl" | head -1)"

if [ -z "$session_file" ]; then
    echo "ERROR: Agent transcript not found for AGENT_ID=$AGENT_ID" >&2
    exit 1
fi

# Single-pass awk. For each transcript line containing a tool_use block, emit
# every block (name + input). The input object is extracted by balanced-brace
# scanning that respects strings and escapes, so escaped quotes/backslashes in
# a Bash command or Grep pattern cannot truncate the capture.
#
# Within one line, blocks are found by repeated find_from() starting after the
# previous block's input object — so a literal "type":"tool_use" inside a prior
# input string cannot be re-matched. The name is taken from the span between
# this block's "type":"tool_use" and its "input": (name always precedes input
# in the block, and the search range excludes any earlier block).
awk \
    -v TAIL="$TAIL" \
    -v MAXCHARS="$MAXCHARS" \
    -v SHOW_EDITS="$SHOW_EDITS" \
    -v TS_KEY='"timestamp":"' \
    -v TU_TYPE='"type":"tool_use"' \
    -v NAME_KEY='"name":"' \
    -v INPUT_KEY='"input":' '
function find_from(line, pat, start,    sl, pos) {
    # absolute position of pat in line at/after start, or 0
    if (start < 1) start = 1
    if (start > length(line)) return 0
    sl = substr(line, start)
    pos = index(sl, pat)
    if (pos == 0) return 0
    return (start - 1) + pos
}

function extract_object(line, start,    i, c, depth, instr, esc) {
    # balanced {...} from start, respecting strings + escapes
    if (substr(line, start, 1) != "{") return ""
    depth = 0; instr = 0; esc = 0
    for (i = start; i <= length(line); i++) {
        c = substr(line, i, 1)
        if (instr) {
            if (esc) { esc = 0; continue }
            if (c == "\\") { esc = 1; continue }
            if (c == "\"") instr = 0
        } else {
            if (c == "\"") instr = 1
            else if (c == "{") depth++
            else if (c == "}") { depth--; if (depth == 0) return substr(line, start, i - start + 1) }
        }
    }
    return ""
}

function extract_ts(line,    p, ts, cpos) {
    p = index(line, TS_KEY)
    if (p == 0) return ""
    ts = substr(line, p + length(TS_KEY))
    cpos = index(ts, "\"")
    if (cpos == 0) return ""
    return substr(ts, 1, cpos - 1)
}

function cap_text(t,    half) {
    # Bound emitted input to MAXCHARS when set (> 0). When the input exceeds
    # the cap, cut the MIDDLE and join with a visible marker so the cut is
    # obvious rather than silent: first half + marker + last half. A middle
    # cut preserves both setup and conclusion (end-truncation would drop the
    # conclusion). MAXCHARS == 0 (--uncapped) emits in full.
    if (MAXCHARS > 0 && length(t) > MAXCHARS) {
        half = int(MAXCHARS / 2)
        return substr(t, 1, half) " ... [middle truncated; use --uncapped for full text] ... " substr(t, length(t) - half + 1)
    }
    return t
}

{
    line = $0
    if (line == "") next
    if (index(line, TU_TYPE) == 0) next

    ts = extract_ts(line)
    pos = 1
    while (1) {
        tu_abs = find_from(line, TU_TYPE, pos)
        if (tu_abs == 0) break

        after_tu = substr(line, tu_abs)
        ipos = index(after_tu, INPUT_KEY)
        name = ""; input_repr = ""
        if (ipos > 0) {
            input_abs = tu_abs + ipos - 1 + length(INPUT_KEY)
            seg = substr(line, tu_abs, ipos - 1)
            npos = index(seg, NAME_KEY)
            if (npos > 0) {
                after_name = substr(seg, npos + length(NAME_KEY))
                qpos = index(after_name, "\"")
                if (qpos > 0) name = substr(after_name, 1, qpos - 1)
            }
            first = substr(line, input_abs, 1)
            if (first == "{") {
                obj = extract_object(line, input_abs)
                if (obj == "") obj = "{...unbalanced...}"
                input_repr = obj
                pos = input_abs + length(obj) + 1
            } else {
                input_repr = substr(line, input_abs, 30)
            }
        }
        if (name == "") name = "unknown"
        # Filter Edit calls by default: they carry no read (not a cheat vector)
        # but their old/new_string payloads are the bulk of the log. Guard the
        # emit — do NOT use `next` (one line can carry several blocks).
        if (SHOW_EDITS + 0 != 0 || name != "Edit") {
            nemit++
            emit_ts[nemit] = ts
            emit_name[nemit] = name
            emit_input[nemit] = cap_text(input_repr)
        }

        if (input_repr == "") pos = tu_abs + length(TU_TYPE)
    }
}

END {
    if (nemit == 0) {
        print "(no tool calls found)"
    } else {
        start = 1
        if (TAIL != "" && TAIL + 0 > 0 && nemit > TAIL + 0) start = nemit - (TAIL + 0) + 1
        for (i = start; i <= nemit; i++)
            printf "[%s] %s %s\n", emit_ts[i], emit_name[i], emit_input[i]
    }
}' "$session_file"
