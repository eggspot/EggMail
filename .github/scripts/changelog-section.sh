#!/usr/bin/env bash
set -euo pipefail

version=${1:?usage: changelog-section.sh <version|Unreleased> [file]}
file=${2:-CHANGELOG.md}

body=$(awk -v wanted="$version" '
  /^## \[/ {
    if (inside) { exit }
    name = $0
    sub(/^## \[/, "", name)
    sub(/\].*$/, "", name)
    if (name == wanted) { inside = 1; next }
  }
  inside && /^\[[^]]+\]: / { next }
  inside {
    lines[++count] = $0
  }
  END {
    first = 1
    while (first <= count && lines[first] ~ /^[[:space:]]*$/) { first++ }
    last = count
    while (last >= first && lines[last] ~ /^[[:space:]]*$/) { last-- }
    for (i = first; i <= last; i++) { print lines[i] }
  }
' "$file")

if [ -z "$body" ]; then
  echo "CHANGELOG section '$version' is missing or empty in $file" >&2
  exit 1
fi
printf '%s\n' "$body"
