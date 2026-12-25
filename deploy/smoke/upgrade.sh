#!/usr/bin/env bash
set -euo pipefail

new=${1:?usage: upgrade.sh <image reference> [<image reference to upgrade from>]}
old=${2:-ghcr.io/eggspot/eggmail:v0.1.0-rc.1}
here=$(cd "$(dirname "$0")" && pwd)

host_ip=${SMOKE_HOST_IP:-}
if [ -z "$host_ip" ]; then
  command -v ip >/dev/null || { echo "this script needs Linux (the 'ip' command) or SMOKE_HOST_IP=<address of this host>"; exit 2; }
  host_ip=$(ip route get 1.1.1.1 | awk '{for (i = 1; i <= NF; i++) if ($i == "src") { print $(i + 1); exit }}')
fi
name=eggmail-upgrade-$$
volume=eggmail-upgrade-data-$$

cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then
    echo "::group::container log"
    docker logs "$name" 2>&1 | tail -n 80 || true
    echo "::endgroup::"
  fi
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker volume rm -f "$volume" >/dev/null 2>&1 || true
}
trap cleanup EXIT

published_port() {
  docker port "$name" "$1/tcp" | head -n 1 | sed 's/.*://'
}

start() {
  docker run -d --name "$name" -p 127.0.0.1::8080 -p 127.0.0.1::5587 -v "$volume:/data" \
    -e "Dns__Servers__0=${host_ip}:5300" -e Delivery__RemotePort=2500 -e Delivery__AllowPrivateMxAddresses=true \
    "$1" >/dev/null
  for _ in $(seq 1 60); do
    [ "$(docker inspect --format '{{.State.Running}}' "$name")" = true ] || { echo "::error::the container of $1 exited"; exit 1; }
    [ "$(docker inspect --format '{{.State.Health.Status}}' "$name")" = healthy ] && return
    sleep 2
  done
  echo "::error::the container of $1 is not healthy after 120 s"
  exit 1
}

smoke() {
  python3 "$here/smoke.py" --api "http://127.0.0.1:$(published_port 8080)" --smtp-host 127.0.0.1 --smtp-port "$(published_port 5587)" \
    --admin-user admin --expect-backend sqlite --host-ip "$host_ip" --timeout 90 "$@"
}

echo "-- $old sends mail and keeps it on a new volume"
docker volume create "$volume" >/dev/null
start "$old"
docker exec "$name" /app/mta --version
password=$(docker logs "$name" 2>&1 | python3 "$here/smoke.py" --print-generated-password)
smoke --admin-password "$password" --tenant-marker create
changed="${password}-Changed-1"
docker stop "$name" >/dev/null
docker rm "$name" >/dev/null

echo "-- $new starts on the same volume"
start "$new"
docker exec "$name" /app/mta --version
copies=$(docker cp "$name:/data/backups" - | tar -t | grep -c 'before-schema-.*\.db$' || true)
[ "$copies" -gt 0 ] || { echo "::error::no copy of the databases was made before the upgrade"; exit 1; }
echo "$copies database files were copied before the upgrade"
smoke --admin-password "$changed" --tenant-marker assert --stop-after signin

echo "-- the upgraded server sends mail"
smoke --admin-password "$changed" --tenant-name "After the upgrade" --domain smoke-upgraded.test
