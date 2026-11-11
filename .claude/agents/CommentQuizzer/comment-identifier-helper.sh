#!/usr/bin/env bash
# comment-identifier-helper.sh — shared comment-identifier definition for the
# review scripts (file-metrics.sh, strip-comments.sh). Sourced, not executed:
#   source "$(dirname <script>)/comment-identifier-helper.sh"
#
# A comment line is one containing comment content and no code, per the
# language's comment syntax (block-aware: /* ... */ and <# ... #> state is
# tracked across lines, so a line starting with * outside a block — a Rust
# *ptr = 5; deref — is code, while inside a block it is a continuation):
#   rs, js, ts, d.ts : // line comments, /* ... */ block comments
#   js/ts            : a same-line /** ... */ JSDoc cast is a type annotation
#                      (code); a JSDoc line with no code on it is a comment
#   css              : /* ... */ block comments only
#   sh               : # line comments
#   ps1              : # line comments, <# ... #> block comments
#
# Functions:
#   comment_markers_for <file>  -> sets LM (line marker), BO (block open),
#                                  BC (block close); empty where the language
#                                  has none of that kind
#   comment_count <file>        -> prints "total<TAB>comment_lines"
#   comment_strip <file> <out>  -> writes the stripped copy to <out>, prints
#                                  a summary on stderr; lines mixing code and
#                                  comments are kept byte-identical and
#                                  reported on stderr as inline candidates
#   code_project <file>         -> prints the code projection of every line
#                                  (comment segments removed per the same
#                                  block-aware scan, internal whitespace runs
#                                  collapsed, trimmed); a comment-only line
#                                  projects to the empty string
#
# A comment marker only counts at line start or after whitespace (boundary
# rule), so `://` in a string, `${var#...}` / `${#arr}` expansions, and
# `a/*b` do not fire. Residuals: a marker inside a string that IS preceded
# by whitespace still fires (e.g. echo "a # b"); a real comment with no
# preceding space is missed (e.g. foo();// note); a /* inside a string can
# still open block state. Verify stripped output with diff-comments.sh
# (same directory).

COMMENT_AWK='
  BEGIN { state = 0; removed = 0; mixed = 0; blocks = 0; prev_comment = 0 }
  function mb(i) { return (i == 1 || substr(line, i - 1, 1) ~ /[[:space:]]/) }
  {
    line = $0
    n = length(line)
    in_block = state
    has_comment = in_block
    saw_code = 0
    jdid = 0
    jdfirst = 0
    i = 1
    while (i <= n) {
      if (in_block) {
        if (BC != "" && substr(line, i, length(BC)) == BC) { in_block = 0; i += length(BC) } else i++
        continue
      }
      if (JD != "" && mb(i) && substr(line, i, 3) == JD) {
        p = index(substr(line, i + 2), BC)
        if (p > 0) { jdid = 1; if (substr(line, 1, i - 1) !~ /[^ \t]/) jdfirst = 1; i = i + 2 + p + length(BC); continue }
        has_comment = 1; in_block = 1; i += 3; continue
      }
      if (BO != "" && mb(i) && substr(line, i, length(BO)) == BO) { has_comment = 1; in_block = 1; i += length(BO); continue }
      if (LM != "" && mb(i) && substr(line, i, length(LM)) == LM) { has_comment = 1; break }
      if (substr(line, i, 1) !~ /^[[:space:]]$/) saw_code = 1
      i++
    }
    state = in_block
    if (jdid && jdfirst && !saw_code) has_comment = 1
    if (saw_code) {
      if (MODE == "strip") print line
      if (MODE == "strip" && has_comment) { mixed++; printf "inline candidate (line %d): %s\n", NR, line > "/dev/stderr" }
      prev_comment = 0
    } else if (has_comment) {
      removed++
      if (!prev_comment) blocks++
      prev_comment = 1
    } else {
      if (MODE == "strip") print line
      prev_comment = 0
    }
  }
  END {
    if (MODE == "strip") {
      kept = NR - removed
      printf "stripped: %s -> %s\n", SRC, OUT > "/dev/stderr"
      printf "lines: %d total, %d comment lines removed in %d comment blocks, %d kept, %d inline candidates\n", NR, removed, blocks, kept, mixed > "/dev/stderr"
      if (state) printf "warning: unterminated block comment at EOF\n" > "/dev/stderr"
    } else {
      printf "%d\t%d\n", NR, removed
    }
  }
'

# CODE_PROJ_AWK — per-line code projection. Same scan as COMMENT_AWK
# (LM/BO/BC/JD, block
# state across lines; a same-line /** ... */ JSDoc cast stays code, a line
# marker drops the rest of the line); comment segments are omitted from the
# projection instead of only being counted. Output is whitespace-normalized
# (internal runs collapsed to one space, trimmed), one projected line per
# input line. A whole-line comment (or a line fully inside a block comment)
# projects to the empty string.
CODE_PROJ_AWK='
  function normalize(s) { gsub(/[ \t]+/, " ", s); sub(/^ +/, "", s); sub(/ +$/, "", s); return s }
  function mb(i) { return (i == 1 || substr(line, i - 1, 1) ~ /[[:space:]]/) }
  {
    sub(/\r$/, "")
    line = $0
    n = length(line)
    in_block = state
    proj = ""
    i = 1
    while (i <= n) {
      if (in_block) {
        if (BC != "" && substr(line, i, length(BC)) == BC) { in_block = 0; i += length(BC) } else i++
        continue
      }
      if (JD != "" && mb(i) && substr(line, i, 3) == JD) {
        p = index(substr(line, i + 2), BC)
        if (p > 0) { proj = proj substr(line, i, p + length(BC) + 1); i = i + 2 + p + length(BC); continue }
        in_block = 1; i += 3; continue
      }
      if (BO != "" && mb(i) && substr(line, i, length(BO)) == BO) { in_block = 1; i += length(BO); continue }
      if (LM != "" && mb(i) && substr(line, i, length(LM)) == LM) break
      proj = proj substr(line, i, 1)
      i++
    }
    state = in_block
    print normalize(proj)
  }
'

comment_markers_for() { # $1=file path -> sets LM, BO, BC
  case "$1" in
    *.rs) LM='//'; BO='/*'; BC='*/'; JD='' ;;
    *.js|*.ts) LM='//'; BO='/*'; BC='*/'; JD='/**' ;;
    *.css) LM=''; BO='/*'; BC='*/'; JD='' ;;
    *.html) LM=''; BO='<!--'; BC='-->'; JD='' ;;
    *.sh) LM='#'; BO=''; BC=''; JD='' ;;
    *.ps1) LM='#'; BO='<#'; BC='#>'; JD='' ;;
    *) printf 'error: no comment syntax defined for %s (supported: .rs .js .ts .css .html .sh .ps1)\n' "$1" >&2; exit 1 ;;
  esac
}

comment_count() { # $1=file -> prints total<TAB>comment_lines
  comment_markers_for "$1"
  awk "$COMMENT_AWK" MODE=count LM="$LM" BO="$BO" BC="$BC" JD="$JD" "$1"
}

comment_strip() { # $1=file $2=out -> stripped copy to $2, summary on stderr
  comment_markers_for "$1"
  awk "$COMMENT_AWK" MODE=strip LM="$LM" BO="$BO" BC="$BC" JD="$JD" SRC="$1" OUT="$2" "$1" > "$2"
}

code_project() { # $1=file -> prints the code projection of every line (see CODE_PROJ_AWK)
  comment_markers_for "$1"
  awk "$CODE_PROJ_AWK" LM="$LM" BO="$BO" BC="$BC" JD="$JD" "$1"
}
