#!/usr/bin/env bash
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
version=$("$here/workspace-version.sh")
smoke='["image","postgres","mailboxes"]'
complete_smoke='["image","image-arm64","upgrade","postgres","mailboxes","sqlite","unbound","kubernetes"]'
kind=$GITHUB_EVENT_NAME

case "$GITHUB_REF" in
  refs/tags/*)
    tag=$GITHUB_REF_NAME
    [ "$GITHUB_EVENT_NAME" = push ] || { echo "::error::a release tag is published only by pushing it, not by a $GITHUB_EVENT_NAME run"; exit 1; }
    [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]] || { echo "::error::$tag is not vMAJOR.MINOR.PATCH[-pre]"; exit 1; }
    [ "v$version" = "$tag" ] || { echo "::error::Cargo.toml says version $version, the tag says $tag"; exit 1; }
    status=$(gh api "repos/$GITHUB_REPOSITORY/compare/main...$GITHUB_SHA" --jq .status)
    case "$status" in
      identical | behind) ;;
      *) echo "::error::the commit of $tag is not on main (compare says $status); merge it first"; exit 1 ;;
    esac
    if "$here/changelog-section.sh" "$version" >/dev/null; then
      echo "CHANGELOG.md has a section for $version"
    elif [[ "$tag" == *-* ]] && "$here/changelog-section.sh" Unreleased >/dev/null; then
      echo "::warning::CHANGELOG.md has no section [$version]; the notes of this pre-release use [Unreleased]"
    else
      echo "::error::CHANGELOG.md has no section [$version]"
      exit 1
    fi
    "$here/image-tag-is-free.sh" "${IMAGE#ghcr.io/}" "$tag"
    kind=tag
    smoke=$complete_smoke
    ;;
  *)
    version="$version-nightly.g${GITHUB_SHA::7}"
    if [ "$GITHUB_EVENT_NAME" = workflow_dispatch ]; then smoke=$complete_smoke; fi
    ;;
esac

green_runs=$(gh api "repos/$GITHUB_REPOSITORY/actions/workflows/ci.yml/runs?head_sha=$GITHUB_SHA&status=success" --jq .total_count)
{
  echo "version=$version"
  echo "kind=$kind"
  echo "smoke=$smoke"
  echo "tested=$([ "${green_runs:-0}" -gt 0 ] && echo true || echo false)"
} | tee -a "$GITHUB_OUTPUT"
