#!/usr/bin/env bash
# strip-comments.sh — strip comment lines from a file into a scratch copy
# (the comment-quiz working file, plan 0075). Never modifies the source.
#
# Usage:
#   .claude/agents/CommentQuizzer/strip-comments.sh -p frontend/conversation.js
#   .claude/agents/CommentQuizzer/strip-comments.sh -p frontend/conversation.js -d <dir>
#
# Output: <dest>/<basename> (default dest: backend/target/tmp/comment-quiz) — the
# source with all comment lines removed, per the language's comment syntax
# (shared helper .claude/agents/CommentQuizzer/comment-identifier-helper.sh). Stripping is
# block-aware, so a
# line starting with * outside a block (a Rust *ptr = 5; deref) is kept, and
# a line starting with * inside a block (a doc-comment continuation) is
# removed. Lines that mix code and comments (trailing `// why`, inline
# `/* ... */`) are kept byte-identical and reported on stderr as inline
# candidates — remove those by hand (the quizzer uses the Edit tool).
# Same-line `/** ... */` JSDoc type casts are code, not candidates.
#
# Flags: -p/--path <rel> (required, repo-relative) |
#        -d/--dest <dir> (default backend/target/tmp/comment-quiz)
#
# Notes:
# - Flat destination: the basename is reused, so strip one target at a time
#   (or use separate -d dirs).
# - String literals are not parsed: a comment marker inside a string can
#   confuse the block state. Verify with diff-comments.sh (same directory)
#   that only comment lines were removed.

set -u

die() { printf 'error: %s\n' "$*" >&2; exit 1; }

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || exit 1
REPO_ROOT=$(git -C "$SCRIPT_DIR" rev-parse --show-toplevel) || exit 1
cd -- "$REPO_ROOT" || exit 1
source "$SCRIPT_DIR/comment-identifier-helper.sh"

DEST=backend/target/tmp/comment-quiz
PATH_ARG=

while [ $# -gt 0 ]; do
  case "$1" in
    -p|--path)  [ $# -ge 2 ] || die "--path requires a value"; PATH_ARG=$2; shift 2 ;;
    -d|--dest)  [ $# -ge 2 ] || die "--dest requires a value"; DEST=$2; shift 2 ;;
    *) die "unknown option: $* (see header comment for usage)" ;;
  esac
done

[ -n "$PATH_ARG" ] || die "missing required --path <file> (see header comment for usage)"
rel=${PATH_ARG#./}
[ -f "$rel" ] || die "'$rel' is not a file in the working tree"

base=$(basename -- "$rel")
mkdir -p -- "$DEST" || die "cannot create directory '$DEST'"
out="$DEST/$base"
[ "$out" -ef "$rel" ] && die "destination resolves to the source file (use a different -d)"

comment_strip "$rel" "$out"
