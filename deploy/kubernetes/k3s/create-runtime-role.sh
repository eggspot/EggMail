#!/usr/bin/env bash
set -euo pipefail

psql -v ON_ERROR_STOP=1 -v password="$RUNTIME_PASSWORD" --username "$POSTGRES_USER" --dbname "$POSTGRES_DB" <<'SQL'
CREATE ROLE eggmail_app LOGIN PASSWORD :'password';
SQL
