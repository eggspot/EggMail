#!/usr/bin/env bash
set -uo pipefail

if [ "${GITHUB_EVENT_NAME:-pull_request}" != "pull_request" ]; then
  echo true
  exit 0
fi

from=
if [ "$(git rev-list --parents -n 1 HEAD 2>/dev/null | wc -w)" -ge 3 ]; then
  from=HEAD^1
else
  base=${1:-}
  if [ -z "$base" ]; then
    echo true
    exit 0
  fi

  if ! git fetch --no-tags --depth=1 --quiet origin "$base" 2>/dev/null; then
    echo true
    exit 0
  fi

  from=$base
fi

if ! files=$(git diff --no-renames --name-only "$from" HEAD 2>/dev/null); then
  echo true
  exit 0
fi

changed=false
while IFS= read -r file; do
  [ -z "$file" ] && continue
  case "$file" in
    docs/operations.md | docs/api.md) echo true; exit 0 ;;
    web-shared/problem.ts | dashboard/src/api/types.ts) echo true; exit 0 ;;
    docs/* | *.md | .github/FUNDING.yml) ;;
    webmail/* | dashboard/* | web-shared/*) changed=web ;;
    *)
      echo true
      exit 0
      ;;
  esac
done <<<"$files"

echo "$changed"
