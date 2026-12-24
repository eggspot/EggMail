#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
version=2.10.1
certificate=${RUNNER_TEMP:-/tmp}/pebble.minica.pem
settings=(-e PEBBLE_VA_NOSLEEP=1 -e PEBBLE_WFE_NONCEREJECT=0 -e PEBBLE_AUTHZREUSE=100)

docker run -d --name challtestsrv --network host "ghcr.io/letsencrypt/pebble-challtestsrv:$version" \
  -http01 "" -https01 "" -tlsalpn01 "" -doh "" -defaultIPv6 "" >/dev/null
docker run -d --name pebble --network host "${settings[@]}" -v "$root/.github/pebble/pebble-config.json:/pebble-config.json:ro" \
  "ghcr.io/letsencrypt/pebble:$version" -config /pebble-config.json -dnsserver 127.0.0.1:8053 >/dev/null
docker run -d --name pebble-eab --network host "${settings[@]}" -v "$root/.github/pebble/pebble-config-eab.json:/pebble-config-eab.json:ro" \
  "ghcr.io/letsencrypt/pebble:$version" -config /pebble-config-eab.json -dnsserver 127.0.0.1:8053 >/dev/null

docker cp pebble:/test/certs/pebble.minica.pem "$certificate"
for directory in https://localhost:14000/dir https://localhost:14100/dir; do
  for _ in $(seq 1 30); do
    curl -sf --cacert "$certificate" "$directory" >/dev/null && break
    sleep 1
  done
  curl -sf --cacert "$certificate" "$directory" >/dev/null || { docker logs pebble; docker logs pebble-eab; exit 1; }
done

{
  echo "EGGMAIL_TEST_ACME_DIRECTORY=https://localhost:14000/dir"
  echo "EGGMAIL_TEST_ACME_EAB_DIRECTORY=https://localhost:14100/dir"
  echo "EGGMAIL_TEST_ACME_CA_FILE=$certificate"
} >> "${GITHUB_ENV:-/dev/stdout}"
