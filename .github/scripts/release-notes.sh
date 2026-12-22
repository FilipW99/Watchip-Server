#!/usr/bin/env bash
# Prints the CHANGELOG.md section for a version, for the GitHub release.
# Wrapped lines are joined, because GitHub shows every line break in
# release notes. Prints nothing if the changelog has no such section.
# Usage: release-notes.sh <version> [<changelog>]
set -euo pipefail

version="$1"
changelog="${2:-CHANGELOG.md}"

awk -v heading="## [$version]" '
  index($0, "## [") == 1 {
    if (found) exit
    if (index($0, heading) == 1) { found = 1; next }
  }
  /^\[[^]]+\]: / { if (found) exit }
  !found { next }
  # A continuation line of a list item: indented, and not a nested item.
  /^ +[^ -]/ && n { sub(/^ +/, " "); buf = buf $0; next }
  { if (n) print buf; buf = $0; n = 1 }
  END { if (n) print buf }
' "$changelog" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}'
