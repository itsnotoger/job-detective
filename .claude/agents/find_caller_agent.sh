#!/bin/bash
set -euo pipefail

# Resolve a subagent's own agent id from the orchestrator transcript.
#
# A subagent that invokes Validation to review its OWN reasoning does not know
# its own agent id (no env var, no self-lookup). Two ways to find it:
#   (a) list mode — dump every Agent spawn in the session (id + starting words +
#       timestamp) so the caller can pick out its own row; or
#   (b) hint mode — the caller supplies the first N words of its starting prompt
#       (7 recommended) and this script finds the Agent spawn whose verbatim prompt
#       BEGINS WITH those words. The match is a word-by-word prefix (case/punct-
#       insensitive), so the hint may be shorter or longer than 7 words: a longer
#       hint narrows the match, a shorter one widens it (possibly AMBIGUOUS —
#       then disambiguate by timestamp via list mode).
#
# Usage:
#   find_caller_agent.sh                          # list all spawns in the session
#   find_caller_agent.sh --list                   # same as no-args
#   find_caller_agent.sh '<first N words of the caller's starting prompt>'
#
# Output / exit codes (no silent fallbacks, no guessing):
#   list mode (no args / --list)                  -> one
#                                   "<agentId>\t<first-7-words>\t<timestamp>" line per
#                                   spawn (stdout); exit 0
#   hint mode, exactly one prefix match           -> print that agentId (stdout); exit 0
#   hint mode, zero prefix matches                -> "NO_MATCH <normalized-hint>" (stderr); exit 1
#   hint mode, more than one prefix match         -> "AMBIGUOUS <normalized-hint>" (stderr), then one
#                                   "<agentId>\t<first-7-words>\t<timestamp>" line per
#                                   matching candidate (stderr); exit 2

# Reuse the exact conventions of session_extract.sh:
#   - shebang + set -euo pipefail
#   - locate the orchestrator transcript via CLAUDE_CODE_SESSION_ID
#   - awk + index()/substr() JSON parsing (no jq/python3/grep)

LIST_MODE=0
HINT=""
case "$#" in
    0)
        LIST_MODE=1
        ;;
    1)
        if [ "$1" = "--list" ]; then
            LIST_MODE=1
        elif [ -z "$1" ]; then
            echo "Usage: $0 [--list | '<first N words of the caller's starting prompt>']" >&2
            exit 1
        else
            HINT="$1"
        fi
        ;;
    *)
        echo "ERROR: expected 0 or 1 argument, got $#" >&2
        echo "Usage: $0 [--list | '<first N words of the caller's starting prompt>']" >&2
        exit 1
        ;;
esac

# Locate the orchestrator transcript (same method as session_extract.sh main mode).
session_file="$(find "$HOME/.claude" -name "${CLAUDE_CODE_SESSION_ID}.jsonl" -type f 2>/dev/null | head -1)"
if [ -z "$session_file" ] || [ ! -f "$session_file" ]; then
    echo "ERROR: Session file not found for CLAUDE_CODE_SESSION_ID=$CLAUDE_CODE_SESSION_ID" >&2
    exit 1
fi

status=0
awk -v HINT="$HINT" -v LIST="$LIST_MODE" '
# JSON field anchors (raw substrings for index(); not regex, so no -v interpolation issue).
# Defined in BEGIN because awk regex/field patterns cannot interpolate -v variables.
BEGIN {
    JSON_TOOL_USE_RESULT = "\"toolUseResult\":"
    JSON_AGENT_ID        = "\"agentId\":"
    JSON_PROMPT_KEY      = "\"prompt\":"
    JSON_TIMESTAMP       = "\"timestamp\":"

    hint_norm = normalize(HINT)
    # Hint word list: split on whitespace, normalize each word. prefix_match
    # compares the caller prompt word-by-word against these (the hint is a
    # prefix, so it may be shorter or longer than 7 words).
    HWC = split(HINT, hwords)
    for (j = 1; j <= HWC; j++) HW[j] = normalize(hwords[j])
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
# and makes \n / \t in the first 7 words split as real whitespace.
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

# First 7 whitespace-delimited words of s, joined by a single space.
function first7(s,    n, words, i, fw) {
    n = split(s, words)
    fw = ""
    for (i = 1; i <= 7 && i <= n; i++) {
        if (i > 1) fw = fw " "
        fw = fw words[i]
    }
    return fw
}

# 1 if the stored caller prompt (CW[i, j]) BEGINS WITH the hint words (HW[1..HWC])
# word-by-word, 0 otherwise. A hint word that normalizes to "" (punctuation-only)
# matches any word position; a prompt shorter than the hint never matches.
function prefix_match(i,    j) {
    if (HWC == 0) return 0
    for (j = 1; j <= HWC; j++) {
        if (j > CWC[i]) return 0
        if (HW[j] != "" && CW[i, j] != HW[j]) return 0
    }
    return 1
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
    C_RAW7[count] = first7(prompt)          # display only (list / AMBIGUOUS rows)
    CWC[count]    = split(prompt, pwords)   # per-word normalized, for prefix_match
    for (j = 1; j <= CWC[count]; j++) CW[count, j] = normalize(pwords[j])
    C_TS[count]   = ts
}

END {
    if (LIST == "1") {
        # List mode: every spawn in the session, id + starting words + timestamp.
        # An empty session (no spawns) is a valid answer: print nothing, exit 0.
        for (i = 1; i <= count; i++) {
            printf "%s\t%s\t%s\n", C_ID[i], C_RAW7[i], C_TS[i]
        }
        exit 0
    }

    if (HWC == 0) {
        printf "NO_MATCH %s (hint has no usable words)\n", hint_norm > "/dev/stderr"
        exit 1
    }

    matches = 0
    for (i = 1; i <= count; i++) if (prefix_match(i)) matches++

    if (matches == 1) {
        for (i = 1; i <= count; i++) if (prefix_match(i)) { print C_ID[i]; break }
        exit 0
    } else if (matches == 0) {
        printf "NO_MATCH %s\n", hint_norm > "/dev/stderr"
        exit 1
    } else {
        printf "AMBIGUOUS %s\n", hint_norm > "/dev/stderr"
        for (i = 1; i <= count; i++) if (prefix_match(i)) {
            printf "%s\t%s\t%s\n", C_ID[i], C_RAW7[i], C_TS[i] > "/dev/stderr"
        }
        exit 2
    }
}
' "$session_file" || status=$?
exit $status
