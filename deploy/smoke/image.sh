#!/usr/bin/env bash
set -euo pipefail

ref=${1:?usage: image.sh <image reference> <expected version>}
expected=${2:?usage: image.sh <image reference> <expected version>}
here=$(cd "$(dirname "$0")" && pwd)

host_ip=${SMOKE_HOST_IP:-}
if [ -z "$host_ip" ]; then
  command -v ip >/dev/null || { echo "this script needs Linux (the 'ip' command) or SMOKE_HOST_IP=<address of this host>"; exit 2; }
  host_ip=$(ip route get 1.1.1.1 | awk '{for (i = 1; i <= NF; i++) if ($i == "src") { print $(i + 1); exit }}')
fi
suffix=$$
volume=eggmail-smoke-data-$suffix
admin_volume=eggmail-smoke-admin-$suffix
name=eggmail-smoke-$suffix

cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then
    echo "::group::container state and log"
    docker inspect --format '{{json .State}}' "$name" 2>/dev/null || true
    docker logs "$name" 2>&1 | tail -n 80 || true
    echo "::endgroup::"
  fi
  docker rm -f "$name" >/dev/null 2>&1 || true
  docker rm -f "$name-inspect" >/dev/null 2>&1 || true
  docker rm -f "$name-acme" >/dev/null 2>&1 || true
  docker volume rm -f "$volume" "$admin_volume" >/dev/null 2>&1 || true
}
trap cleanup EXIT

echo "-- anonymous pull of $ref"
anonymous_config=$(mktemp -d)
DOCKER_CONFIG=$anonymous_config docker pull --quiet "$ref" >/dev/null
rm -rf "$anonymous_config"
docker image inspect --format 'size {{.Size}} bytes, os/arch {{.Os}}/{{.Architecture}}' "$ref"

echo "-- the image holds both web apps and the licences"
docker create --name "$name-inspect" "$ref" >/dev/null
contents=$(docker export "$name-inspect" | tar -t)
for file in app/mta app/wwwroot/index.html app/wwwroot/mail/index.html \
  licenses/LICENSE-MIT licenses/LICENSE-APACHE licenses/THIRD-PARTY-NOTICES.txt; do
  grep -qx "$file" <<<"$contents" || { echo "::error::the image lacks /$file"; exit 1; }
done

echo "-- --version"
actual=$(docker run --rm "$ref" --version)
[ "$actual" = "$expected" ] || { echo "::error::--version printed '$actual', expected '$expected'"; exit 1; }

echo "-- --healthcheck without a server must fail cleanly (exit 1), not crash"
set +e
docker run --rm "$ref" --healthcheck
code=$?
set -e
[ "$code" -eq 1 ] || { echo "::error::--healthcheck without a server exited $code, expected 1"; exit 1; }

echo "-- mta admin create on a fresh volume"
admin_password=$(openssl rand -hex 12)Aa1
docker volume create "$admin_volume" >/dev/null
docker run --rm -v "$admin_volume:/data" -e MTA_ADMIN_PASSWORD="$admin_password" "$ref" admin create --user smokeadmin

echo "-- a configuration that cannot work stops the start (exit code 2) with a message that names the variable"
set +e
refused=$(docker run --rm -e EGGMAIL_ACME_EMAIL=ops@example.com "$ref" 2>&1)
code=$?
set -e
[ "$code" -eq 2 ] || { echo "$refused"; echo "::error::EGGMAIL_ACME_EMAIL without EGGMAIL_HOSTNAME exited $code, expected 2"; exit 1; }
echo "$refused" | grep -q 'EGGMAIL_ACME_EMAIL needs EGGMAIL_HOSTNAME' || { echo "$refused"; echo "::error::the refusal does not name the variable"; exit 1; }

echo "-- THE QUICK START: start the server with nothing configured (ports published on 127.0.0.1 only, chosen by Docker)"
docker volume create "$volume" >/dev/null
docker run -d --name "$name" -p 127.0.0.1::8080 -p 127.0.0.1::5587 -p 127.0.0.1::4465 -p 127.0.0.1::8443 -v "$volume:/data" \
  -e "Dns__Servers__0=${host_ip}:5300" -e Delivery__RemotePort=2500 -e Delivery__AllowPrivateMxAddresses=true \
  "$ref" >/dev/null
http_port=$(docker port "$name" 8080/tcp | head -n 1 | sed 's/.*://')
smtp_port=$(docker port "$name" 5587/tcp | head -n 1 | sed 's/.*://')
smtps_port=$(docker port "$name" 4465/tcp | head -n 1 | sed 's/.*://')
https_port=$(docker port "$name" 8443/tcp | head -n 1 | sed 's/.*://')

wait_healthy() {
  for i in $(seq 1 60); do
    health=$(docker inspect --format '{{if .State.Health}}{{.State.Health.Status}}{{else}}none{{end}}' "$name")
    running=$(docker inspect --format '{{.State.Running}}' "$name")
    [ "$running" = "true" ] || { echo "::error::container exited"; exit 1; }
    [ "$health" = "healthy" ] && break
    [ "$health" = "none" ] && { echo "::error::the image has no HEALTHCHECK"; exit 1; }
    sleep 2
  done
  [ "$health" = "healthy" ] || { echo "::error::container health is '$health' after 120 s"; docker inspect --format '{{json .State.Health}}' "$name"; exit 1; }
  echo "healthy after about $((i * 2)) s"
}
echo "-- wait for Docker's health status (HEALTHCHECK of the image)"
wait_healthy

echo "-- docker exec /app/mta --healthcheck, --version"
docker exec "$name" /app/mta --healthcheck
docker exec "$name" /app/mta --version

echo "-- startup warning for synchronous=OFF"
docker logs "$name" 2>&1 | grep -i "synchronous=OFF" >/dev/null || { echo "::error::startup warning for synchronous=OFF missing"; exit 1; }

echo "-- the log says the certificate is self-signed, and holds the generated administrator password exactly once"
docker logs "$name" 2>&1 | grep 'SELF-SIGNED' >/dev/null || { echo "::error::the log does not say that the certificate is self-signed"; exit 1; }
password=$(docker logs "$name" 2>&1 | python3 "$here/smoke.py" --print-generated-password)

echo "-- end to end (sign in with the generated password; STARTTLS, implicit TLS, API; HTTPS; self-signed)"
python3 "$here/smoke.py" --api "http://127.0.0.1:${http_port}" --smtp-host 127.0.0.1 --smtp-port "$smtp_port" --smtps-port "$smtps_port" --https-port "$https_port" \
  --api-send --expect-self-signed --tenant-marker create --admin-user admin --admin-password "$password" --expect-backend sqlite --host-ip "$host_ip" --timeout 90

echo "-- restart: no second password, the changed password signs in (the generated one is gone), the data is still there"
docker restart "$name" >/dev/null
wait_healthy
again=$(docker logs "$name" 2>&1 | python3 "$here/smoke.py" --print-generated-password)
[ "$again" = "$password" ] || { echo "::error::the password in the log changed across a restart"; exit 1; }
changed="${password}-Changed-1"
python3 "$here/smoke.py" --api "http://127.0.0.1:$(docker port "$name" 8080/tcp | head -n 1 | sed 's/.*://')" --admin-user admin --admin-password "$changed" --expect-backend sqlite \
  --tenant-marker assert --stop-after signin

echo "-- lost password: the documented recovery command (the notice and the README print it) makes another administrator on the stopped container's volume"
docker stop "$name" >/dev/null
docker run --rm -v "$volume:/data" -e MTA_ADMIN_PASSWORD="$admin_password" "$ref" admin create --user rescue
docker start "$name" >/dev/null
wait_healthy
python3 "$here/smoke.py" --api "http://127.0.0.1:$(docker port "$name" 8080/tcp | head -n 1 | sed 's/.*://')" --admin-user rescue --admin-password "$admin_password" --expect-backend sqlite \
  --tenant-marker assert --stop-after signin

echo "-- the real-server recipe: EGGMAIL_HOSTNAME + EGGMAIL_ACME_EMAIL start the HTTP-01 listener on port 80 as the non-root image user"
docker run -d --name "$name-acme" -p 127.0.0.1::80 -p 127.0.0.1::8080 \
  -e EGGMAIL_HOSTNAME=mail.smoke.test -e EGGMAIL_ACME_EMAIL=ops@smoke.test -e EGGMAIL_ACME_DIRECTORY=http://127.0.0.1:9/directory \
  "$ref" >/dev/null
acme_http=$(docker port "$name-acme" 8080/tcp | head -n 1 | sed 's/.*://')
acme_challenge=$(docker port "$name-acme" 80/tcp | head -n 1 | sed 's/.*://')
for _ in $(seq 1 60); do
  curl -fsS "http://127.0.0.1:${acme_http}/healthz" >/dev/null 2>&1 && break
  [ "$(docker inspect --format '{{.State.Running}}' "$name-acme")" = "true" ] || { docker logs "$name-acme" 2>&1 | tail -n 40; echo "::error::the ACME container exited"; exit 1; }
  sleep 2
done
token=abcdefghijklmnopqrstuvwxyz0123456789ABCDEFG
status=""
for _ in $(seq 1 30); do
  status=$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:${acme_challenge}/.well-known/acme-challenge/${token}" || true)
  [ "$status" = "404" ] && break
  sleep 2
done
[ "$status" = "404" ] || { docker logs "$name-acme" 2>&1 | tail -n 40; echo "::error::the HTTP-01 listener on container port 80 answered '$status' for an unknown token, expected 404"; exit 1; }
curl -fsS "http://127.0.0.1:${acme_http}/healthz" >/dev/null
echo "HTTP-01 listener answers 404 for an unknown token on container port 80"
