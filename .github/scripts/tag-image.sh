#!/usr/bin/env bash
set -euo pipefail

ref=${1:?usage: tag-image.sh <image@digest> <tags, one per line>}
digest=${ref#*@}
mapfile -t tags < <(sed '/^$/d' <<<"${2:-}")
[ "${#tags[@]}" -gt 0 ] || { echo "::error::there are no tags for this run"; exit 1; }

arguments=()
for tag in "${tags[@]}"; do arguments+=(-t "$tag"); done
docker buildx imagetools create "${arguments[@]}" "$ref"

for tag in "${tags[@]}"; do
  found=$(docker buildx imagetools inspect "$tag" --format '{{json .Manifest}}' | jq -r .digest)
  [ "$found" = "$digest" ] || { echo "::error::$tag points at $found, expected $digest"; exit 1; }
  echo "$tag -> $digest"
done
