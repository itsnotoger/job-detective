#!/usr/bin/env bash
# file-metrics.sh — line/comment metrics for the 0077 (line counts) / 0075 (comment counts)
# standing review scope: git-tracked commentable files (extension .rs, .js, .d.ts, .css,
# .html, .sh, or .ps1) anywhere under backend/, frontend/, or data/, plus root-level
# files with those extensions. Listing mode also prints a "tracked baseline" footer: the
# line-count over ALL git-tracked files (any extension) excluding paths with a .sqlx
# segment and files ending .lock, further restricted to the --prefix(es) when supplied
# — the conventional all-files line-count baseline.
# A comment line is one containing comment content and no code, per the
# language's comment syntax (shared helper
# .claude/agents/CommentQuizzer/comment-identifier-helper.sh:
# rs/js/ts // + /* */; css /* */ only; html <!-- --> only; sh #;
# ps1 # + <# #>).
#
# Usage examples (run the script directly — do NOT nest `bash` around it):
#   .claude/agents/CommentQuizzer/file-metrics.sh -p frontend/conversation.js                       # single file: one table row under a header
#   .claude/agents/CommentQuizzer/file-metrics.sh -p frontend/conversation.js --no-header           # same, raw line: path<TAB>total<TAB>comments<TAB>share%
#   .claude/agents/CommentQuizzer/file-metrics.sh -m comments --sort share --min-lines 40           # 0075 re-index (top comment share)
#   .claude/agents/CommentQuizzer/file-metrics.sh -m lines -n 20                                    # 0077 re-index (largest files)
#   .claude/agents/CommentQuizzer/file-metrics.sh --sort share --top 50                             # top 50 by comment share, default 'both' columns
#   .claude/agents/CommentQuizzer/file-metrics.sh -m comments --sort count --prefix frontend/       # listing restricted to a path prefix (repeatable)
#
# Flags: -p/--path <rel> (one tracked in-scope file, overrides the listing)
#        -m/--mode <lines|comments|both> (default both) | -n/--top <N> (default 20)
#        --min-lines <N> (default 0) | --sort <count|share> (default count)
#        --prefix <rel> (repeatable; listing mode only: restricts to files under the given path prefix)
#        --no-header (single-file mode only: raw tab-separated line instead of a table row)
#
# Repo root is resolved from the script's own location via git, so it works
# from any CWD.

set -u

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || exit 1
REPO_ROOT=$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel) || exit 1
cd -- "$REPO_ROOT" || exit 1
source "$SCRIPT_DIR/comment-identifier-helper.sh"

SCOPE_RE='^(backend|frontend|data)/.+\.(rs|js|css|d\.ts|sh|ps1|html)$|^[^/]+\.(rs|js|css|d\.ts|sh|ps1|html)$'
TAB=$'\t'

MODE=both
TOP=20
MIN_LINES=0
SORT=count
PATH_ARG=
NO_HEADER=0
PREFIXES=

while [ $# -gt 0 ]; do
  case "$1" in
    -p|--path)   [ $# -ge 2 ] || die "--path requires a value"; PATH_ARG=$2; shift 2 ;;
    -m|--mode)   [ $# -ge 2 ] || die "--mode requires a value"; MODE=$2; shift 2 ;;
    -n|--top)    [ $# -ge 2 ] || die "--top requires a value"; TOP=$2; shift 2 ;;
    --min-lines) [ $# -ge 2 ] || die "--min-lines requires a value"; MIN_LINES=$2; shift 2 ;;
    --sort)      [ $# -ge 2 ] || die "--sort requires a value"; SORT=$2; shift 2 ;;
    --prefix)    [ $# -ge 2 ] || die "--prefix requires a value"; PREFIXES="$PREFIXES $2"; shift 2 ;;
    --no-header) NO_HEADER=1; shift ;;
    *) die "unknown option: $1 (see header comment for usage)" ;;
  esac
done

case "$MODE" in lines|comments|both) ;; *) die "invalid --mode '$MODE' (expected: lines, comments, both)" ;; esac
case "$SORT" in count|share) ;; *) die "invalid --sort '$SORT' (expected: count, share)" ;; esac
case "$TOP" in *[!0-9]*|'') die "--top must be a positive integer, got '$TOP'" ;; esac
[ "$TOP" -ge 1 ] || die "--top must be >= 1"
case "$MIN_LINES" in *[!0-9]*|'') die "--min-lines must be a non-negative integer, got '$MIN_LINES'" ;; esac

share_of() { # $1=comments $2=total -> percent with 1 decimal
  awk -v c="$1" -v t="$2" 'BEGIN { if (t + 0 > 0) printf "%.1f", c * 100 / t; else printf "0.0" }'
}

count_file() { # $1=path -> prints "total<TAB>comments" (shared comment definition)
  comment_count "$1"
}

if [ -n "$PATH_ARG" ]; then
  rel=${PATH_ARG#./}
  printf '%s\n' "$rel" | grep -qE "$SCOPE_RE" || die "'$rel' is not in the review scope (commentable files under backend/, frontend/, or data/, or root-level, with extension .rs, .js, .d.ts, .css, .html, .sh, or .ps1)"
  git ls-files --error-unmatch -- "$rel" >/dev/null 2>&1 || die "'$rel' is not a git-tracked file"
  [ -f "$rel" ] || die "'$rel' is tracked but not present in the working tree"
  tc=$(count_file "$rel")
  t=${tc%%"$TAB"*}
  c=${tc#*"$TAB"}
  s=$(share_of "$c" "$t")
  if [ "$NO_HEADER" = 1 ]; then
    printf '%s\t%s\t%s\t%s%%\n' "$rel" "$t" "$c" "$s"
  else
    printf '| file | lines | comments | share |\n|---|---|---|---|\n'
    printf '| %s | %s | %s | %s%% |\n' "$rel" "$t" "$c" "$s"
  fi
  exit 0
fi

files=$(git ls-files | grep -E "$SCOPE_RE")
[ -n "$files" ] || die "no in-scope tracked files found (backend/ or frontend/ with .rs, .js, .d.ts, .css, .html)"
if [ -n "$PREFIXES" ]; then
  pat=$(printf '%s' "$PREFIXES" | sed 's/^ //; s/ /|/g')
  files=$(printf '%s\n' "$files" | grep -E "^($pat)")
  [ -n "$files" ] || die "no in-scope files under prefix(es): ${PREFIXES# }"
fi

# Footer totals cover the (possibly prefix-filtered) review scope; --min-lines filters table rows only.
rows=''
n_files=0
n_lines=0
n_comments=0
while IFS= read -r f; do
  [ -n "$f" ] || continue
  [ -f "$f" ] || die "tracked file missing from working tree: $f"
  tc=$(count_file "$f")
  t=${tc%%"$TAB"*}
  c=${tc#*"$TAB"}
  n_files=$((n_files + 1))
  n_lines=$((n_lines + t))
  n_comments=$((n_comments + c))
  if [ "$t" -lt "$MIN_LINES" ]; then continue; fi
  s=$(share_of "$c" "$t")
  rows="${rows}${f}${TAB}${t}${TAB}${c}${TAB}${s}
"
done <<< "$files"

if [ -n "$rows" ]; then
  if [ "$SORT" = share ]; then
    sorted=$(printf '%s' "$rows" | sort -t "$TAB" -k4,4gr -k3,3nr -k1,1)
  elif [ "$MODE" = lines ]; then
    sorted=$(printf '%s' "$rows" | sort -t "$TAB" -k2,2nr -k1,1)
  else
    sorted=$(printf '%s' "$rows" | sort -t "$TAB" -k3,3nr -k1,1)
  fi
  top=$(printf '%s\n' "$sorted" | head -n "$TOP")
else
  top=''
fi

case "$MODE" in
  lines)
    printf '| file | lines |\n|---|---|\n'
    if [ -n "$top" ]; then
      while IFS="$TAB" read -r f t c s; do
        printf '| %s | %s |\n' "$f" "$t"
      done <<< "$top"
    fi
    ;;
  comments)
    printf '| file | comments | lines | share |\n|---|---|---|---|\n'
    if [ -n "$top" ]; then
      while IFS="$TAB" read -r f t c s; do
        printf '| %s | %s | %s | %s%% |\n' "$f" "$c" "$t" "$s"
      done <<< "$top"
    fi
    ;;
  both)
    printf '| file | lines | comments | share |\n|---|---|---|---|\n'
    if [ -n "$top" ]; then
      while IFS="$TAB" read -r f t c s; do
        printf '| %s | %s | %s | %s%% |\n' "$f" "$t" "$c" "$s"
      done <<< "$top"
    fi
    ;;
esac
printf 'total: %s files, %s lines, %s comment lines\n' "$n_files" "$n_lines" "$n_comments"

# Tracked baseline: file count AND line count over the same (prefix-filtered) file set —
# all git-tracked files (any extension) excluding paths with a .sqlx segment and files
# ending .lock, further restricted to the --prefix(es) when supplied — using the same
# awk-NR line semantics as the per-file totals above; no comment counting.
# Listing mode only (-p exits above).
tracked_files=$(git ls-files)
if [ -n "$PREFIXES" ]; then
  tracked_files=$(printf '%s\n' "$tracked_files" | grep -E "^($pat)")
fi
baseline_files=()
while IFS= read -r f; do
  [ -n "$f" ] || continue
  case "/$f/" in */.sqlx/*) continue ;; esac   # exclude (a): a .sqlx path segment
  case "$f" in *.lock) continue ;; esac        # exclude (b): filename ends .lock
  [ -f "$f" ] || continue                      # skip missing from working tree
  baseline_files+=("$f")
done <<< "$tracked_files"
if [ "${#baseline_files[@]}" -gt 0 ]; then
  b_files=${#baseline_files[@]}
  b_lines=$(awk 'END { print NR }' "${baseline_files[@]}")
else
  b_files=0
  b_lines=0
fi
printf 'tracked baseline: %s files, %s lines (both counts over: all tracked files excl. .sqlx and *.lock, restricted to the prefix(es) when supplied)\n' "$b_files" "$b_lines"
