#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../.."
temporary=${RUNNER_TEMP:?RUNNER_TEMP names a directory for downloads and rendered files}
kubeconform_version=0.8.0
kubeconform_digest=9bc2bffbf71f261128533edaf912153948b7ff238f9a531ae6d34466ec287883

export EGGMAIL_HOSTNAME=mail.example.com EGGMAIL_IMAGE=ghcr.io/eggspot/eggmail:nightly SMOKE_HOST_IP=127.0.0.1
export EGGMAIL_DB_PASSWORD=x EGGMAIL_SPAM_FILTER_PASSWORD=x

check_compose() {
  local files=()
  for file in "$@"; do files+=(-f "$file"); done
  docker compose "${files[@]}" config --quiet
  echo "ok   $*"
}

extras=()
for name in mailboxes spam-filter virus-scan acme-http unbound; do extras+=("deploy/compose/compose.$name.yaml"); done
for main in deploy/compose/compose.yaml deploy/compose/compose.postgres.yaml; do
  check_compose "$main"
  for extra in "${extras[@]}"; do check_compose "$main" "$extra"; done
  check_compose "$main" "${extras[@]}" deploy/smoke/compose.smoke.yaml
done
(cd deploy/compose && docker compose --env-file .env.example -f compose.yaml config --quiet)
docker compose -f bench/compare/compose.yaml --profile '*' config --quiet
docker compose -f bench/compare/compose.yaml -f bench/compare/compose.postfix-tmpfs.yaml --profile postfix config --quiet

archive=$temporary/kubeconform.tgz
curl -fsSL -o "$archive" "https://github.com/yannh/kubeconform/releases/download/v$kubeconform_version/kubeconform-linux-amd64.tar.gz"
echo "$kubeconform_digest  $archive" | sha256sum -c -
tar -xzf "$archive" -C "$temporary" kubeconform

rendered=$temporary/kubernetes
cp -R deploy/kubernetes "$rendered"
render() {
  local overlay=$1
  kustomize build "$rendered/$overlay" > "$temporary/$overlay.yaml"
  "$temporary/kubeconform" -strict -summary -kubernetes-version 1.31.0 "$temporary/$overlay.yaml"
}

for overlay in sqlite postgres k3s; do render "$overlay"; done
for variant in sqlite postgres; do
  mkdir "$rendered/$variant-with-everything"
  {
    printf 'apiVersion: kustomize.config.k8s.io/v1beta1\nkind: Kustomization\nresources:\n  - ../%s\ncomponents:\n' "$variant"
    for component in deploy/kubernetes/components/*/; do printf '  - ../components/%s\n' "$(basename "$component")"; done
  } > "$rendered/$variant-with-everything/kustomization.yaml"
  render "$variant-with-everything"
  for part in 'name: unbound' 'name: rspamd' 'name: clamav' 'port: 993' 'ObjectStorage__Bucket: eggmail'; do
    grep -q "$part" "$temporary/$variant-with-everything.yaml" || { echo "::error::$variant with every component lacks '$part'"; exit 1; }
  done
done
