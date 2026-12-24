#!/usr/bin/env bash
set -euo pipefail

variant=${1:?usage: compose.sh <postgres|sqlite|unbound|mailboxes> <image reference>}
ref=${2:?usage: compose.sh <postgres|sqlite|unbound|mailboxes> <image reference>}
here=$(cd "$(dirname "$0")" && pwd)
project=eggmail-smoke-$$
work=$(mktemp -d)
cp -R "$here/../compose/." "$work/"
cp "$here/compose.smoke.yaml" "$work/"

export EGGMAIL_IMAGE=$ref
export EGGMAIL_HOSTNAME=smoke.eggmail.test
EGGMAIL_DB_PASSWORD=$(openssl rand -hex 12)
export EGGMAIL_DB_PASSWORD
EGGMAIL_SPAM_FILTER_PASSWORD=$(openssl rand -hex 12)
export EGGMAIL_SPAM_FILTER_PASSWORD
SMOKE_HOST_IP=${SMOKE_HOST_IP:-}
if [ -z "$SMOKE_HOST_IP" ]; then
  command -v ip >/dev/null || { echo "this script needs Linux (the 'ip' command) or SMOKE_HOST_IP=<address of this host>"; exit 2; }
  SMOKE_HOST_IP=$(ip route get 1.1.1.1 | awk '{for (i = 1; i <= NF; i++) if ($i == "src") { print $(i + 1); exit }}')
fi
export SMOKE_HOST_IP
admin_password=$(openssl rand -hex 12)Aa1
case "$variant" in postgres | mailboxes) export EGGMAIL_ADMIN_PASSWORD=$admin_password ;; esac

case "$variant" in
  postgres) files=(-f compose.postgres.yaml -f compose.smoke.yaml) ;;
  sqlite) files=(-f compose.yaml) ;;
  unbound) files=(-f compose.yaml -f compose.unbound.yaml) ;;
  mailboxes) files=(-f compose.postgres.yaml -f compose.mailboxes.yaml -f compose.spam-filter.yaml -f compose.smoke.yaml) ;;
  *) echo "unknown variant $variant"; exit 64 ;;
esac

dc() { docker compose -p "$project" "${files[@]}" "$@"; }

cd "$work"
cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then
    echo "::group::compose state and logs"
    dc ps -a || true
    dc logs --no-color --tail 80 || true
    echo "::endgroup::"
  fi
  dc down -v --remove-orphans >/dev/null 2>&1 || true
  cd /
  rm -rf "$work"
}
trap cleanup EXIT

echo "-- docker compose config (${variant})"
dc config --quiet

echo "-- pull the images (up to 3 attempts)"
for attempt in 1 2 3; do
  if dc pull --quiet; then break; fi
  [ "$attempt" -lt 3 ] || { echo "::error::could not pull the images"; exit 1; }
  sleep $((attempt * 10))
done

echo "-- docker compose up --wait (every service with a healthcheck must become healthy)"
dc up -d --wait --wait-timeout 150

echo "-- the compose healthcheck uses /app/mta; run it by hand too"
dc exec -T eggmail /app/mta --healthcheck

case "$variant" in
  postgres)
    python3 "$here/smoke.py" --admin-user admin --admin-password "$admin_password" --expect-backend postgres --smtp-port 587 --host-ip "$SMOKE_HOST_IP" --timeout 90
    ;;
  mailboxes)
    python3 "$here/smoke.py" --admin-user admin --admin-password "$admin_password" --expect-backend postgres --smtp-port 587 \
      --receive-port 25 --imaps-port 993 --expect-spam-check --host-ip "$SMOKE_HOST_IP" --timeout 90
    ;;
  sqlite)
    generated=$(dc logs --no-color eggmail | python3 "$here/smoke.py" --print-generated-password)
    python3 "$here/smoke.py" --admin-user admin --admin-password "$generated" --expect-backend sqlite --stop-after signin
    ;;
  unbound)
    generated=$(dc logs --no-color eggmail | python3 "$here/smoke.py" --print-generated-password)
    python3 "$here/smoke.py" --admin-user admin --admin-password "$generated" --expect-backend sqlite --stop-after signin
    echo "-- EggMail runs with the resolver settings of the override (the environment of the running container)"
    container_env=$(docker inspect --format '{{range .Config.Env}}{{println .}}{{end}}' "$(dc ps -q eggmail)")
    echo "$container_env" | grep -qx 'Dns__TrustAuthenticatedData=true' || { echo "::error::the running container lacks Dns__TrustAuthenticatedData=true"; exit 1; }
    echo "$container_env" | grep -qx 'Dns__Servers__0=172.30.53.53' || { echo "::error::the running container lacks Dns__Servers__0=172.30.53.53"; exit 1; }
    echo "-- Unbound validates DNSSEC: a DNSSEC-signed name (cloudflare.com) answers with the AD flag, sigfail (a broken signature) answers SERVFAIL"
    signed=""
    for _ in $(seq 1 10); do
      signed=$(dc exec -T unbound drill -D cloudflare.com @127.0.0.1 A || true)
      if echo "$signed" | grep -qE '^;; flags:.* ad[ ;]'; then break; fi
      sleep 3
    done
    echo "$signed" | grep -E '^;; flags:.* ad[ ;]' >/dev/null || { echo "$signed"; echo "::error::no AD flag for cloudflare.com"; exit 1; }
    broken=""
    for _ in $(seq 1 5); do
      broken=$(dc exec -T unbound drill sigfail.verteiltesysteme.net @127.0.0.1 A || true)
      if echo "$broken" | grep -q 'rcode: SERVFAIL'; then break; fi
      sleep 3
    done
    echo "$broken" | grep -q 'rcode: SERVFAIL' || { echo "$broken"; echo "::error::sigfail.verteiltesysteme.net did not fail validation"; exit 1; }
    ;;
esac
