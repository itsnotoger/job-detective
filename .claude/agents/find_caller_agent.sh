#!/bin/bash
set -euo pipefail

# Resolve a subagent's own agent id from the orchestrator transcript.
#
# A subagent that invokes Validation to review its OWN reasoning does not know
# its own agent id (no env var, no self-lookup). Instead the caller supplies the
# first 5 words of its starting prompt, and this script searches the orchestrator
# transcript for the Agent spawn whose verbatim prompt matches that prefix.
#
# Usage:
#   find_caller_agent.sh '<first 5 words of the caller's starting prompt>'
#
# Output / exit codes (no silent fallbacks, no guessing):
#   exactly one normalized match -> print that agentId (stdout); exit 0
#   zero matches                 -> "NO_MATCH <normalized-hint>" (stderr); exit 1
#   more than one match          -> "AMBIGUOUS <normalized-hint>" (stderr), then one
#                                   "<agentId>\t<first-5-words>\t<timestamp>" line per
#                                   matching candidate (stderr); exit 2

# Reuse the exact conventions of session_extract.sh:
#   - shebang + set -euo pipefail
#   - locate the orchestrator transcript via CLAUDE_CODE_SESSION_ID
#   - awk + index()/substr() JSON parsing (no jq/python3/grep)

if [ $# -lt 1 ] || [ -z "${1:-}" ]; then
    echo "Usage: $0 '<first 5 words of the caller's starting prompt>'" >&2
    exit 1
fi
HINT="$1"

# Locate the orchestrator transcript (same method as session_extract.sh main mode).
session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"
if [ -z "$session_file" ] || [ ! -f "$session_file" ]; then
    echo "ERROR: Session file not found for CLAUDE_CODE_SESSION_ID=$CLAUDE_CODE_SESSION_ID" >&2
    exit 1
fi

status=0
awk -v HINT="$HINT" '
# JSON field anchors (raw substrings for index(); not regex, so no -v interpolation issue).
# Defined in BEGIN because awk regex/field patterns cannot interpolate -v variables.
BEGIN {
    JSON_TOOL_USE_RESULT = "\"toolUseResult\":"
    JSON_AGENT_ID        = "\"agentId\":"
    JSON_PROMPT_KEY      = "\"prompt\":"
    JSON_TIMESTAMP       = "\"timestamp\":"

    hint_norm = normalize(HINT)
    count = 0
}

# Trim, collapse whitespace, lowercase, and strip all non-alphanumeric characters.
# (Stripping non-alphanumeric already removes whitespace, so the final form is a
# contiguous lowercase alphanumeric string. A hint with or without an apostrophe,
# quotes, or extra spacing all normalize identically.)
function normalize(s) {
    s = tolower(s)
    gsub(/[^a-z0-9]/, "", s)
    return s
}

# Fully unescape a JSON string value for a given `"key":` anchor.
# Returns "" if the key is absent or its value is not a string.
# True unescaping (not the literal-escape convention of session_extract.sh):
# \" -> "  \\ -> \  \/ -> /  \n \t \r \b \f -> real control chars. This is what
# makes the clean unescaped prompt visible (\"Validation\" seen as "Validation")
# and makes \n / \t in the first 5 words split as real whitespace.
function extract_json_string(line, key,    pos, rest, i, c, nc, result) {
    pos = index(line, key)
    if (pos == 0) return ""
    rest = substr(line, pos + length(key))
    if (substr(rest, 1, 1) != "\"") return ""
    rest = substr(rest, 2)
    result = ""
    for (i = 1; i <= length(rest); i++) {
        c = substr(rest, i, 1)
        if (c == "\\") {
            nc = substr(rest, i + 1, 1)
            if (nc == "\"")      { result = result "\"";  i++ }
            else if (nc == "\\") { result = result "\\";  i++ }
            else if (nc == "/")  { result = result "/";   i++ }
            else if (nc == "n")  { result = result "\n";  i++ }
            else if (nc == "t")  { result = result "\t";  i++ }
            else if (nc == "r")  { result = result "\r";  i++ }
            else if (nc == "b")  { result = result "\b";  i++ }
            else if (nc == "f")  { result = result "\f";  i++ }
            else                 { result = result c nc;  i++ }
        } else if (c == "\"") {
            break
        } else {
            result = result c
        }
    }
    return result
}

# First 5 whitespace-delimited words of s, joined by a single space.
function first5(s,    n, words, i, fw) {
    n = split(s, words)
    fw = ""
    for (i = 1; i <= 5 && i <= n; i++) {
        if (i > 1) fw = fw " "
        fw = fw words[i]
    }
    return fw
}

{
    line = $0
    if (line == "") next

    # Only Agent-spawn tool results: a toolUseResult carrying an agentId + prompt.
    tr_pos = index(line, JSON_TOOL_USE_RESULT)
    if (tr_pos == 0) next
    # Anchor all key lookups to the toolUseResult object so escaped quotes in
    # earlier message content (or inside the prompt value itself) cannot false-match.
    tr = substr(line, tr_pos)
    if (index(tr, JSON_AGENT_ID) == 0) next
    if (index(tr, JSON_PROMPT_KEY) == 0) next

    # agentId (hex value, no escaping needed). a begins with the opening quote
    # of the value; skip it, then find the closing quote.
    a = substr(tr, index(tr, JSON_AGENT_ID) + length(JSON_AGENT_ID))
    if (substr(a, 1, 1) != "\"") next
    a = substr(a, 2)
    cp = index(a, "\"")
    if (cp == 0) next
    agentId = substr(a, 1, cp - 1)
    if (agentId == "") next

    # prompt (fully unescaped)
    prompt = extract_json_string(tr, JSON_PROMPT_KEY)

    # timestamp (top-level on the enclosing line; ISO 8601, no escaping needed).
    # t begins with the opening quote; skip it, then find the closing quote.
    ts = ""
    tp = index(line, JSON_TIMESTAMP)
    if (tp > 0) {
        t = substr(line, tp + length(JSON_TIMESTAMP))
        if (substr(t, 1, 1) == "\"") {
            t = substr(t, 2)
            cp = index(t, "\"")
            if (cp > 0) ts = substr(t, 1, cp - 1)
        }
    }

    count++
    C_ID[count]   = agentId
    C_RAW5[count] = first5(prompt)
    C_NORM[count] = normalize(C_RAW5[count])
    C_TS[count]   = ts
}

END {
    matches = 0
    for (i = 1; i <= count; i++) if (C_NORM[i] == hint_norm) matches++

    if (matches == 1) {
        for (i = 1; i <= count; i++) if (C_NORM[i] == hint_norm) { print C_ID[i]; break }
        exit 0
    } else if (matches == 0) {
        printf "NO_MATCH %s\n", hint_norm > "/dev/stderr"
        exit 1
    } else {
        printf "AMBIGUOUS %s\n", hint_norm > "/dev/stderr"
        for (i = 1; i <= count; i++) if (C_NORM[i] == hint_norm) {
            printf "%s\t%s\t%s\n", C_ID[i], C_RAW5[i], C_TS[i] > "/dev/stderr"
        }
        exit 2
    }
}
' "$session_file" || status=$?
exit $status
