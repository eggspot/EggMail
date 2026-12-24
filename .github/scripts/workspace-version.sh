#!/usr/bin/env bash
set -euo pipefail

version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' "${1:-Cargo.toml}")
[ -n "$version" ] || { echo "no version under [workspace.package]" >&2; exit 1; }
echo "$version"
