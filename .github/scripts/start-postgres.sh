#!/usr/bin/env bash
set -euo pipefail

docker run -d --name pg -p 5432:5432 -e POSTGRES_USER=eggmail -e POSTGRES_PASSWORD=eggmail -e POSTGRES_DB=postgres postgres:17 \
  -c max_connections=600 -c fsync=off -c synchronous_commit=off -c full_page_writes=off >/dev/null

good_answers=0
for _ in $(seq 1 60); do
  if docker exec pg psql -h 127.0.0.1 -U eggmail -d postgres -qAt -c 'select 1' >/dev/null 2>&1; then
    good_answers=$((good_answers + 1))
    [ "$good_answers" -lt 3 ] || break
  else
    good_answers=0
  fi
  sleep 1
done
[ "$good_answers" -ge 3 ] || { docker logs --tail 50 pg; echo "::error::PostgreSQL did not become ready"; exit 1; }

echo "EGGMAIL_TEST_POSTGRES=Host=localhost;Port=5432;Username=eggmail;Password=eggmail;Database=postgres" >> "${GITHUB_ENV:-/dev/stdout}"
