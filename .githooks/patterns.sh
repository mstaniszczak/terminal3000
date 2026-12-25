# Shared patterns for the commit identity hooks. Sourced, never executed.
# Keeping them in one file guarantees that pre-push checks at least as much
# as commit-msg and pre-commit do.

# Extended regex, matched case-insensitively, one line at a time, against
# commit and tag messages: co-author trailers and lines that credit a tool.
ATTRIBUTION_RE='^[[:space:]]*co-authored-by:|^[^[:alnum:]]*generated (with|by) '

# A clone may keep more patterns in a file next to this one that is not part
# of the repository. It can only add to the above, and a file that is there
# but gives nothing blocks, like every other error in a hook.
if [ -e "$(dirname "$0")/patterns.local.sh" ]; then
  EXTRA_ATTRIBUTION_RE=
  . "$(dirname "$0")/patterns.local.sh" || exit 1
  if [ -z "$EXTRA_ATTRIBUTION_RE" ]; then
    echo "BLOCKED: patterns.local.sh sets no EXTRA_ATTRIBUTION_RE." >&2
    exit 1
  fi
  ATTRIBUTION_RE="$ATTRIBUTION_RE|$EXTRA_ATTRIBUTION_RE"
fi

# Extended regex for the only e-mail form allowed for authors, committers and
# taggers: the private GitHub noreply address.
NOREPLY_RE='^[0-9]+\+[^@[:space:]]+@users\.noreply\.github\.com$'
