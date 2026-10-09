#!/bin/bash
set -euo pipefail

# Resolve the caller subagent id of the Validation agent that is running this
# script.
#
# Mechanism (compaction-immune, no prompt content involved):
#   While this script runs, the calling Validation agent (V) is actively
#   appending to its own transcript, and the LAST LINE of that file is the
#   assistant message carrying the tool call to this very script. So V is the
#   agent-*.jsonl whose last line references this script by name (basename of
#   $0) and whose meta.json is agentType "Validation". The caller id is then
#   read straight from V's own meta.json field "parentAgentId", which the
#   harness sets for every subagent-spawned agent (absent for depth-1 agents
#   spawned directly by the orchestrator).
#
# Usage:
#   find_caller_agent.sh              # self mode
#
# Self mode output / exit codes (no silent fallbacks, no guessing):
#   exactly one candidate, parentAgentId present -> print caller id (stdout); exit 0
#   exactly one candidate, no parentAgentId      -> "NO_CALLER ..." (stderr): the candidate was
#                                   spawned directly by the orchestrator (depth 1); the
#                                   orchestrator must pass subagent_ids explicitly; exit 1
#   zero candidates                             -> "NO_MATCH ..." (stderr) + the 3 newest
#                                   transcripts with their last lines, for diagnosis; exit 1
#   more than one candidate                     -> "AMBIGUOUS ..." (stderr) + one
#                                   "<agentId>\t<mtime-epoch>" line per candidate; exit 2

# Reuse the exact conventions of session_extract.sh:
#   - shebang + set -euo pipefail
#   - locate the session transcript via CLAUDE_CODE_SESSION_ID
#   - awk + index()/substr() JSON parsing (no jq/python3/grep)

if [ "$#" -ne 0 ]; then
    echo "Usage: $0" >&2
    exit 1
fi

# Locate the session transcript (same method as session_extract.sh main mode).
session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"
if [ -z "$session_file" ] || [ ! -f "$session_file" ]; then
    echo "ERROR: Session file not found for CLAUDE_CODE_SESSION_ID=$CLAUDE_CODE_SESSION_ID" >&2
    exit 1
fi
# Subagent transcripts live in a directory named after the session id,
# alongside the session .jsonl file: {proj}/{sessionId}/subagents/agent-*.jsonl
subagents_dir="$(dirname "$session_file")/$(basename "$session_file" .jsonl)/subagents"

# ---- self mode ----

if [ ! -d "$subagents_dir" ]; then
    echo "NO_MATCH: no subagents dir at $subagents_dir (session has no subagent transcripts)" >&2
    exit 1
fi

MARKER="$(basename "$0")"
C_ID=()
C_PARENT=()
C_PATH=()

for f in "$subagents_dir"/agent-*.jsonl; do
    [ -e "$f" ] || continue

    # Last line of the transcript. While an agent is actively running a tool
    # call, this is the assistant message carrying that tool call, so the file
    # of the agent currently running this script is the only one whose last
    # line references the script by name.
    last="$(awk 'END{print}' "$f")"
    case "$last" in
        *"$MARKER"*) ;;
        *) continue ;;
    esac

    meta="${f%.jsonl}.meta.json"
    if [ ! -f "$meta" ]; then
        echo "ERROR: transcript $f has no meta file $meta (broken session state)" >&2
        exit 1
    fi

    # agentType and parentAgentId are plain (unescaped) JSON string values.
    fields="$(awk '
    function get(key,    pos, rest, cp) {
        pos = index($0, key)
        if (pos == 0) return ""
        rest = substr($0, pos + length(key))
        if (substr(rest, 1, 1) != "\"") return ""
        rest = substr(rest, 2)
        cp = index(rest, "\"")
        if (cp == 0) return ""
        return substr(rest, 1, cp - 1)
    }
    NR == 1 { print get("\"agentType\":\"") "\t" get("\"parentAgentId\":\"") }
    ' "$meta")"
    IFS=$'\t' read -r agent_type parent_id <<< "$fields"

    # Strict contract: only a Validation agent may use self mode.
    if [ "$agent_type" != "Validation" ]; then
        continue
    fi

    id="$(basename "$f" .jsonl)"
    id="${id#agent-}"
    C_ID+=("$id")
    C_PARENT+=("$parent_id")
    C_PATH+=("$f")
done

n=${#C_ID[@]}

if [ "$n" -eq 1 ]; then
    if [ -n "${C_PARENT[0]}" ]; then
        printf '%s\n' "${C_PARENT[0]}"
        exit 0
    fi
    echo "NO_CALLER: $C_ID[0] was spawned directly by the orchestrator (depth 1: its meta.json has no parentAgentId). The orchestrator must pass subagent_ids explicitly; there is no caller subagent to resolve." >&2
    exit 1
fi

if [ "$n" -eq 0 ]; then
    echo "NO_MATCH: no Validation agent transcript whose last line references $MARKER" >&2
    echo "3 newest transcripts in $subagents_dir (last line of each):" >&2
    # awk NR<=3 instead of head: head would SIGPIPE sort under pipefail.
    find "$subagents_dir" -name 'agent-*.jsonl' -type f -printf '%T@\t%p\n' 2>/dev/null \
        | sort -rn | awk 'NR<=3' | while IFS=$'\t' read -r _ts p; do
            l="$(awk 'END{print}' "$p")"
            printf '  %s  last: %.160s\n' "$(basename "$p")" "$l" >&2
        done
    exit 1
fi

echo "AMBIGUOUS: $n Validation transcripts reference $MARKER in their last line (concurrent Validation agents?):" >&2
for i in "${!C_ID[@]}"; do
    printf '  %s\t%s\n' "${C_ID[$i]}" "$(stat -c %Y "${C_PATH[$i]}")" >&2
done
exit 2
