#!/usr/bin/env bash
set -euo pipefail

repository=${1:?usage: image-tag-is-free.sh <owner/image> <tag>}
tag=${2:?usage: image-tag-is-free.sh <owner/image> <tag>}

token=$(curl -fsS "https://ghcr.io/token?scope=repository:$repository:pull" | jq -r .token)
status=$(curl -sS -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $token" \
  -H 'Accept: application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json' \
  "https://ghcr.io/v2/$repository/manifests/$tag")
case "$status" in
  404) echo "$repository:$tag does not exist yet" ;;
  200) echo "::error::$repository:$tag exists, and published version tags never move. Release a new version."; exit 1 ;;
  *) echo "::error::the registry answered $status for $repository:$tag"; exit 1 ;;
esac
