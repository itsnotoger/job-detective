#!/usr/bin/env bash
# diff-comments.sh — verify that two versions of a file differ ONLY by
# comment lines (the "only comments were removed/changed" check, plan 0075).
# Never modifies either input. Use this instead of ad-hoc diff/grep/PowerShell
# variants (they prompt for permission).
#
# Usage:
#   .claude/agents/CommentQuizzer/diff-comments.sh -p frontend/conversation.js
#   .claude/agents/CommentQuizzer/diff-comments.sh -p frontend/conversation.js -c <candidate>
#   .claude/agents/CommentQuizzer/diff-comments.sh -p frontend/conversation.js --git
#
# Modes:
# - Default (strip) mode: original = the working-tree file -p, candidate =
#   backend/target/tmp/comment-quiz/<basename> (the strip-comments.sh default
#   dest) — i.e. "did the strip remove only comment lines?"
# - --git mode: original = HEAD:<file> (via git), candidate = the working-tree
#   file -p itself — i.e. "do my working-tree edits change only comment lines?"
#
# Each line is one of: BLANK (empty/whitespace-only), COMMENT (a whole-line
# comment per the shared definition in comment-identifier-helper.sh, with block
# state tracked per file so a * line is judged by its actual block context),
# or CODE (everything else — lines mixing code and comments count as code).
# BLANK lines split in two: a SEPARATOR blank (its nearest non-blank line above
# is CODE, or it is file-leading) is load-bearing — removing it could flip which
# rule a comment appears to document — and must survive in order; a CLUSTER
# blank (its nearest non-blank line above is a COMMENT line) is cosmetic and may
# be freely added/removed like COMMENT lines. A separator blank is load-bearing
# only if tracing DOWN from it (skipping blanks, through comment lines) reaches
# a CODE line — a blank whose down-trace runs off EOF (e.g. above a trailing
# comment block) is cosmetic; file-leading blanks keep the old rule. CODE lines must survive in the
# same order, CODE-EQUIVALENT: two CODE lines are equivalent iff their code
# projections match (comment segments removed per the same block-aware scan,
# internal whitespace collapsed, trimmed — the helper's CODE_PROJ_AWK), so
# removing an inline comment (x: 1; /* why */ -> x: 1;) is comment-only.
# Trailing CR is normalized on read (CRLF working tree vs LF blob).
#
# Exit 0: every difference is a comment line (or a cluster blank line) — prints
#   "diff-comments: OK <orig> vs <cand>: N comment line(s) removed, M added"
#   (the label becomes "comment/blank line(s)" when free blanks are in the count)
# Exit 1: a non-comment line was removed/added/modified — prints each
#   offending line with its line number, plus a summary.
#
# Flags: -p/--path <rel> (required, repo-relative) |
#        -c/--candidate <path> (strip mode only, default
#        backend/target/tmp/comment-quiz/<basename>) |
#        --git (compare the working-tree file against HEAD; -c not allowed)
#
# Notes:
# - Same-line /** ... */ JSDoc casts are code (same rule as the helper).
# - String literals are not parsed (same limitation as the helper).

set -u

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || exit 1
REPO_ROOT=$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel) || exit 1
cd -- "$REPO_ROOT" || exit 1
source "$SCRIPT_DIR/comment-identifier-helper.sh"

PATH_ARG=
CAND=
GITMODE=

while [ $# -gt 0 ]; do
  case "$1" in
    -p|--path)      [ $# -ge 2 ] || die "--path requires a value"; PATH_ARG=$2; shift 2 ;;
    -c|--candidate) [ $# -ge 2 ] || die "--candidate requires a value"; CAND=$2; shift 2 ;;
    -g|--git) GITMODE=1; shift ;;
    *) die "unknown option: $* (see header comment for usage)" ;;
  esac
done

[ -n "$PATH_ARG" ] || die "missing required --path <file> (see header comment for usage)"
[ -n "$GITMODE" ] && [ -n "$CAND" ] && die "--candidate is not allowed with --git (the candidate is the working-tree file)"
rel=${PATH_ARG#./}
[ -f "$rel" ] || die "'$rel' is not a file in the working tree"

ORIG_LABEL="$rel"
if [ -n "$GITMODE" ]; then
  # git mode: original = HEAD:<rel> (materialized to a scratch file),
  # candidate = the working-tree file itself
  [ -n "$CAND" ] || CAND="$rel"
  ORIG_TMP="backend/target/tmp/diff-comments-orig/$(basename -- "$rel")"
  mkdir -p backend/target/tmp/diff-comments-orig
  git -C "$REPO_ROOT" show "HEAD:$rel" > "$ORIG_TMP" 2>/dev/null || die "'$rel' is not tracked at HEAD (new file?)"
  ORIG_FILE="$ORIG_TMP"
  ORIG_LABEL="HEAD:$rel"
else
  # strip mode: candidate = the standard strip scratch dest
  [ -n "$CAND" ] || CAND="backend/target/tmp/comment-quiz/$(basename -- "$rel")"
  ORIG_FILE="$rel"
fi
[ -f "$CAND" ] || die "candidate '$CAND' not found (run strip-comments.sh -p $rel first, or pass -c)"

comment_markers_for "$rel" # sets LM BO BC JD

# Precompute per line (per file, with that file's own block state):
#   class: 2 = CODE (has code), 1 = COMMENT (comment content, no code), 0 = BLANK;
#          a BLANK is reclassified to 1 when its nearest non-blank line above is
#          a COMMENT line (cluster blank); a separator blank (nearest non-blank
#          line above is CODE, or file-leading) stays 0 — a forward scan tracks
#          the last non-blank line's class (lo/lc); blank lines never update it.
#          END then reclassifies a separator blank (0) to 1 when its downward
#          trace (skipping blanks, through comment lines) never reaches CODE
#   proj:  the code projection (comment segments removed, whitespace normalized)
# Then two-pointer walk: advance both pointers on equivalent lines (raw-equal,
# or both CODE with equal projections); on a mismatch, consume the side whose
# line is a COMMENT line. A mismatch where both sides are non-comment is a code
# change (FAIL).
awk -v ORIG="$ORIG_LABEL" -v CANDF="$CAND" -v LM="$LM" -v BO="$BO" -v BC="$BC" -v JD="$JD" '
function analyze(line, state,    n, in_block, has_comment, saw_code, jdid, jdfirst, i, p, proj) {
  n = length(line); in_block = state; has_comment = in_block; saw_code = 0; jdid = 0; jdfirst = 0; proj = ""
  i = 1
  while (i <= n) {
    if (in_block) {
      if (BC != "" && substr(line, i, length(BC)) == BC) { in_block = 0; i += length(BC) } else i++
      continue
    }
    if (JD != "" && substr(line, i, 3) == JD) {
      p = index(substr(line, i + 2), BC)
      if (p > 0) { jdid = 1; if (substr(line, 1, i - 1) !~ /[^ \t]/) jdfirst = 1; proj = proj substr(line, i, p + length(BC) + 1); i = i + 2 + p + length(BC); continue }
      has_comment = 1; in_block = 1; i += 3; continue
    }
    if (BO != "" && substr(line, i, length(BO)) == BO) { has_comment = 1; in_block = 1; i += length(BO); continue }
    if (LM != "" && substr(line, i, length(LM)) == LM) { has_comment = 1; break }
    if (substr(line, i, 1) !~ /^[[:space:]]$/) saw_code = 1
    proj = proj substr(line, i, 1)
    i++
  }
  if (jdid && jdfirst && !saw_code) has_comment = 1
  gsub(/[ \t]+/, " ", proj)
  sub(/^ +/, "", proj); sub(/ +$/, "", proj)
  V_state = in_block
  V_saw_code = saw_code
  V_has_comment = has_comment
  V_proj = proj
}
function cls(saw, has) { if (saw) return 2; if (has) return 1; return 0 }
# orig line a vs cand line b: raw-equal, or both CODE with equal projections.
# Exception: a raw-equal pair whose orig side is a separator BLANK matches only
# a cand separator BLANK — the load-bearing blank must survive as one.
function oeqc(a, b) { if (O[a] == C[b]) return (Oc[a] != 0 || Cc[b] == 0); return (Oc[a] == 2 && Cc[b] == 2 && Op[a] == Cp[b]) }
{ sub(/\r$/, "") }
NR == FNR { O[FNR] = $0; no = FNR; analyze($0, so); so = V_state; oc = cls(V_saw_code, V_has_comment); if (oc == 0 && lo == 1) oc = 1; if (oc != 0) lo = oc; Oc[FNR] = oc; Ob[FNR] = (oc == 1 && O[FNR] ~ /^[ \t]*$/); Op[FNR] = V_proj; next }
{ C[FNR] = $0; nc = FNR; analyze($0, sc); sc = V_state; cc = cls(V_saw_code, V_has_comment); if (cc == 0 && lc == 1) cc = 1; if (cc != 0) lc = cc; Cc[FNR] = cc; Cb[FNR] = (cc == 1 && C[FNR] ~ /^[ \t]*$/); Cp[FNR] = V_proj }
END {
  # Refined separator rule: a separator blank (class 0: nearest non-blank
  # above is CODE) is load-bearing only if a downward trace — skipping blanks,
  # continuing through comment lines — reaches a CODE line; a trace that runs
  # off the end of the file (e.g. a blank above a trailing comment block) is
  # cosmetic and is reclassified as a cluster blank. File-leading blanks
  # (no non-blank above, k < fno/fnc) keep their old class.
  fno = 0
  for (k = 1; k <= no; k++) if (O[k] !~ /^[ \t]*$/) { fno = k; break }
  fnc = 0
  for (k = 1; k <= nc; k++) if (C[k] !~ /^[ \t]*$/) { fnc = k; break }
  for (k = 1; k <= no; k++) {
    if (Oc[k] != 0 || k < fno) continue
    lb = 0
    for (m = k + 1; m <= no; m++) {
      if (O[m] ~ /^[ \t]*$/) continue
      if (Oc[m] == 2) { lb = 1; break }
    }
    if (!lb) { Oc[k] = 1; Ob[k] = 1 }
  }
  for (k = 1; k <= nc; k++) {
    if (Cc[k] != 0 || k < fnc) continue
    lb = 0
    for (m = k + 1; m <= nc; m++) {
      if (C[m] ~ /^[ \t]*$/) continue
      if (Cc[m] == 2) { lb = 1; break }
    }
    if (!lb) { Cc[k] = 1; Cb[k] = 1 }
  }
  i = 1; j = 1
  rem = 0; add = 0; bad = 0; re = 0; ae = 0
  while (i <= no || j <= nc) {
    if (i <= no && j <= nc && oeqc(i, j)) { i++; j++; continue }
    ro = (i <= no && Oc[i] == 1)
    rc = (j <= nc && Cc[j] == 1)
    if (i <= no && j <= nc) {
      if (ro && !rc) { rem++; if (Ob[i]) re++; i++; continue }
      if (!ro && rc) { add++; if (Cb[j]) ae++; j++; continue }
      if (ro && rc) {
        if (i + 1 <= no && oeqc(i + 1, j)) { rem++; if (Ob[i]) re++; i++; continue }
        if (j + 1 <= nc && oeqc(i, j + 1)) { add++; if (Cb[j]) ae++; j++; continue }
        rem++; add++; if (Ob[i]) re++; if (Cb[j]) ae++; i++; j++; continue
      }
      if (j + 1 <= nc && oeqc(i, j + 1)) {
        bad++
        printf "diff-comments: non-comment added — cand line %d: %s\n", j, C[j]
        j++
        continue
      }
      if (i + 1 <= no && oeqc(i + 1, j)) {
        bad++
        printf "diff-comments: non-comment removed — orig line %d: %s\n", i, O[i]
        i++
        continue
      }
      bad++
      printf "diff-comments: code modified — orig line %d: %s\n", i, O[i]
      printf "diff-comments:               cand line %d: %s\n", j, C[j]
      i++; j++
      continue
    }
    if (i <= no) {
      if (ro) { rem++; if (Ob[i]) re++; i++ } else { bad++; printf "diff-comments: non-comment removed — orig line %d: %s\n", i, O[i] }
      i++; continue
    }
    if (rc) { add++; if (Cb[j]) ae++; j++ } else { bad++; printf "diff-comments: non-comment added — cand line %d: %s\n", j, C[j] }
    j++
  }
  lbl = (re + ae > 0) ? "comment/blank line(s)" : "comment line(s)"
  if (bad > 0) {
    printf "diff-comments: MISMATCH %s vs %s: %d non-comment line(s) changed (plus %d %s removed, %d added)\n", ORIG, CANDF, bad, rem, lbl, add
    exit 1
  }
  printf "diff-comments: OK %s vs %s: %d %s removed, %d added\n", ORIG, CANDF, rem, lbl, add
  exit 0
}
' "$ORIG_FILE" "$CAND"
