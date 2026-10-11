#!/bin/bash
set -euo pipefail

# Resolve the caller subagent id of the Validation agent that is running this
# script.
#
# Transcript layout (compaction-immune, no prompt content involved):
#   Every subagent's transcript lives in {proj}/{sessionId}/subagents/ as
#   agent-<id>.jsonl with a sibling agent-<id>.meta.json carrying "agentType"
#   and "parentAgentId" (the harness sets parentAgentId for every
#   subagent-spawned agent; it is absent for depth-1 agents spawned directly
#   by the orchestrator). The Validation agent V running this script is itself
#   a subagent, so V's own transcript is among the candidates: the file whose
#   last WINDOW lines reference this script by name (basename of $0) and whose
#   meta.json is agentType "Validation". The caller id is then read straight
#   from V's meta.json field "parentAgentId".
#
# First-invocation hedge:
#   While this script runs, V's own invocation of it is still being flushed
#   to V's transcript, so on the very FIRST run the marker may not yet be
#   present in the last WINDOW lines. NO_MATCH is therefore TRANSIENT by
#   contract: retry the script exactly ONCE. A SECOND NO_MATCH means a layout
#   assumption above broke (loud, no fallback).
#
# Historical note: this script once shipped with two stacked bugs, each alone
# sufficient to cause every run to NO_MATCH:
#   1. an awk get() whose quote check consumed the value's opening quote
#      twice, so agentType parsed as empty for every candidate;
#   2. `grep -q` in a pipefail pipeline: early exit SIGPIPEs tail mid-flush,
#      failing the pipeline on large windows (size-dependent race).
# Both are fixed; the transient hedge is retained for the genuine first-run
# flush case only.
#
# Freshness filter:
#   Old finished agents' final reports also quote the script name in their
#   last WINDOW lines, so a candidate only counts if its transcript mtime is
#   within FRESH seconds.
#
# Usage:
#   find_caller_agent.sh                 # self mode
#   find_caller_agent.sh --list [N]      # list mode: every agent-*.jsonl with a .meta.json
#                                        # sibling, newest first, capped at N (default 10).
#                                        # No filters. Header "# session: <id> — <total> agents,
#                                        # showing <shown> newest" when truncation happened
#                                        # (total > shown), else the uncapped "# session: <id> —
#                                        # <total> agents, newest first"; then per agent
#                                        # "<agentId>  age=<N>s" + raw meta verbatim.
#                                        # Missing subagents dir -> 0-agent header, exit 0.
#
# Self mode output / exit codes (no silent fallbacks, no guessing):
#   exactly one candidate, parentAgentId present -> print caller id (stdout); exit 0
#   exactly one candidate, no parentAgentId      -> "NO_CALLER ..." (stderr): the candidate was
#                                   spawned directly by the orchestrator (depth 1); there is no
#                                   caller subagent to review; exit 1
#   zero candidates                             -> "NO_MATCH ..." (stderr): TRANSIENT — may occur
#                                   on a first invocation (this script's own invocation not yet
#                                   flushed into the running agent's transcript); retry once; a
#                                   second NO_MATCH means the layout assumption broke. Ends with
#                                   a hint to run --list [N]; exit 1
#   more than one candidate                     -> "AMBIGUOUS ..." (stderr) + one
#                                   "<agentId>\t<mtime-epoch>" line per candidate; exit 2

# Reuse the exact conventions of session_extract.sh:
#   - shebang + set -euo pipefail
#   - locate the session transcript via CLAUDE_CODE_SESSION_ID
#   - awk + index()/substr() JSON parsing (no jq/python3)

if [ "$#" -eq 0 ]; then
    MODE="self"
    LIMIT=""
elif [ "$#" -eq 1 ] && [ "$1" = "--list" ]; then
    MODE="list"
    LIMIT=10
elif [ "$#" -eq 2 ] && [ "$1" = "--list" ] && [[ "$2" =~ ^[1-9][0-9]*$ ]]; then
    MODE="list"
    LIMIT="$2"
else
    echo "Usage: $0 [--list [N]]" >&2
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

# ---- list mode ----

if [ "$MODE" = "list" ]; then
    NOW="$(date +%s)"
    n=0
    if [ -d "$subagents_dir" ]; then
        for f in "$subagents_dir"/agent-*.jsonl; do
            [ -f "$f" ] || continue
            [ -f "${f%.jsonl}.meta.json" ] || continue
            n=$((n + 1))
        done
    fi
    shown=$((n < LIMIT ? n : LIMIT))
    if [ "$n" -gt "$shown" ]; then
        echo "# session: ${CLAUDE_CODE_SESSION_ID} — $n agents, showing $shown newest"
    else
        echo "# session: ${CLAUDE_CODE_SESSION_ID} — $n agents, newest first"
    fi
    if [ "$n" -gt 0 ]; then
        # One-shot enumeration, no polling. No head after sort (SIGPIPE under
        # pipefail). Cap via awk NR<=n: bare pattern keeps consuming ALL input
        # (prints only first n) so sort drains cleanly — an explicit exit
        # would SIGPIPE sort under pipefail.
        find "$subagents_dir" -name 'agent-*.jsonl' -type f -printf '%T@\t%p\n' 2>/dev/null \
            | sort -rn | awk -v n="$LIMIT" 'NR<=n' | while IFS=$'\t' read -r _ts p; do
                meta="${p%.jsonl}.meta.json"
                [ -f "$meta" ] || continue
                id="$(basename "$p" .jsonl)"
                id="${id#agent-}"
                age=$((NOW - $(stat -c %Y "$p")))
                printf '%s  age=%ss\n' "$id" "$age"
                # command substitution strips any trailing newline, so the
                # block is exactly one line of verbatim meta even if the file
                # lacks a final newline.
                printf '%s\n' "$(cat "$meta")"
            done
    fi
    exit 0
fi

# ---- self mode ----

if [ ! -d "$subagents_dir" ]; then
    echo "NO_MATCH: no subagents dir at $subagents_dir (session has no subagent transcripts)" >&2
    exit 1
fi

MARKER="$(basename "$0")"
WINDOW=10  # tail lines scanned per candidate transcript
FRESH=60   # max transcript age (seconds) for a candidate to count
NOW="$(date +%s)"

C_ID=()
C_PARENT=()
C_PATH=()
n=0

# Single scan, no polling: if this script's own invocation record is not yet
# flushed into V's transcript on the first run, the first run simply gets
# NO_MATCH and the caller retries once (see the first-invocation hedge above).
for f in "$subagents_dir"/agent-*.jsonl; do
    [ -e "$f" ] || continue

    meta="${f%.jsonl}.meta.json"
    [ -f "$meta" ] || continue

    # Freshness: old finished agents quote the script name in their final
    # reports, so only recently-touched transcripts are candidates.
    mt="$(stat -c %Y "$f")"
    age=$((NOW - mt))
    if [ "$age" -gt "$FRESH" ]; then
        continue
    fi

    # No -q: grep -q exits on first match and SIGPIPEs tail while it flushes
    # the rest of the window; under pipefail that fails the pipeline and
    # spuriously skips healthy candidates (worse the bigger the window).
    # Plain grep -F consumes all input, so the pipeline is race-free.
    tail -n "$WINDOW" "$f" | grep -F "$MARKER" >/dev/null || continue

    # agentType and parentAgentId are plain (unescaped) JSON string values.
    # get() keys include the value's opening quote, so rest starts directly
    # at the value: read up to the closing quote.
    fields="$(awk '
    function get(key,    pos, rest, cp) {
        pos = index($0, key)
        if (pos == 0) return ""
        rest = substr($0, pos + length(key))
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
    n=$((n + 1))
done

if [ "$n" -eq 1 ]; then
    if [ -n "${C_PARENT[0]}" ]; then
        printf '%s\n' "${C_PARENT[0]}"
        exit 0
    fi
    echo "NO_CALLER: $C_ID[0] was spawned directly by the orchestrator (depth 1: its meta.json has no parentAgentId); there is no caller subagent to review. Proceed with the main session and subagent_ids if given." >&2
    exit 1
fi

if [ "$n" -eq 0 ]; then
    echo "NO_MATCH: no fresh Validation agent transcript whose last $WINDOW lines reference $MARKER" >&2
    echo "TRANSIENT: on a first invocation this script's own invocation may not be flushed into the running agent's transcript yet, so the marker can be absent. Retry this script exactly ONCE; a SECOND NO_MATCH means a layout assumption broke." >&2
    echo "HINT: to inspect this session's agents (id, age, meta), run: $0 --list [N]" >&2
    exit 1
fi

echo "AMBIGUOUS: $n Validation transcripts reference $MARKER in their last $WINDOW lines (concurrent Validation agents?):" >&2
for i in "${!C_ID[@]}"; do
    printf '  %s\t%s\n' "${C_ID[$i]}" "$(stat -c %Y "${C_PATH[$i]}")" >&2
done
exit 2
