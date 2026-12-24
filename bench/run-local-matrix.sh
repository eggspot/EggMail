#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

show_help() {
  cat <<'HELP'
bench/run-local-matrix.sh: the throughput matrix of docs/benchmarks.md on this machine

  --messages 30000     messages per run (a third of them in the delivery runs)
  --runs 3             runs of each configuration
  --connections 16     connections of the load generator
  --size 2048          bytes per message
  --out FOLDER         results (artifacts/bench/<UTC time>); must be empty or missing
  --postgres auto      auto, local (initdb, pg_ctl and psql on PATH), docker, or skip
  --quick              one run of 10,000 messages of each configuration, to check the setup

BENCH_LABEL replaces the first line of the table.
HELP
}

messages=30000
runs=3
connections=16
size=2048
out=""
postgres=auto
quick=false
while [ $# -gt 0 ]; do
  case "$1" in
    --messages) messages="$2"; shift ;;
    --runs) runs="$2"; shift ;;
    --connections) connections="$2"; shift ;;
    --size) size="$2"; shift ;;
    --out) out="$2"; shift ;;
    --postgres) postgres="$2"; shift ;;
    --quick) quick=true ;;
    -h|--help) show_help; exit 0 ;;
    *) echo "unknown option $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
if [ "$quick" = true ]; then messages=10000; runs=1; fi
delivery_messages=$(( messages / 3 ))
[ -n "$out" ] || out="artifacts/bench/$(date -u +%Y%m%dT%H%M%SZ)"
if [ -d "$out" ] && [ -n "$(ls -A "$out")" ]; then echo "--out $out exists and is not empty" >&2; exit 2; fi
mkdir -p "$out"
out="$(cd "$out" && pwd)"
exec > >(tee -a "$out/run.log") 2>&1

echo "== build"
cargo build --release --locked -p eggmail-bench --bin mta-bench --bin mta-tools
harness=(target/release/mta-bench pipeline)

cores="$(getconf _NPROCESSORS_ONLN 2>/dev/null || sysctl -n hw.ncpu)"
{
  echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "host: $(uname -srm)"
  echo "cores: $cores"
  if [ -r /proc/cpuinfo ]; then grep -m1 'model name' /proc/cpuinfo || true; free -m | head -2 || true
  else sysctl -n machdep.cpu.brand_string 2>/dev/null || true; echo "memory bytes: $(sysctl -n hw.memsize 2>/dev/null || true)"; fi
  rustc --version
  echo "disk of the results folder: $(df -h "$out" | tail -n 1)"
} | tee "$out/machine.txt"

pg_mode=skip
pg_port=0
pg_container="eggmail-bench-pg-$$"
pg_cleanup() {
  case "$pg_mode" in
    docker) docker rm -f "$pg_container" >/dev/null 2>&1 || true ;;
    local) pg_ctl -D "$out/pgdata" -m fast stop >/dev/null 2>&1 || true ;;
  esac
}
trap pg_cleanup EXIT

free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }

start_postgres() {
  local want="$1"
  if [ "$want" = skip ]; then return 0; fi
  pg_port="$(free_port)"
  if { [ "$want" = auto ] || [ "$want" = local ]; } && command -v initdb >/dev/null 2>&1 && command -v pg_ctl >/dev/null 2>&1 && command -v psql >/dev/null 2>&1; then
    echo "== PostgreSQL from the binaries on PATH, throwaway cluster in $out/pgdata (default durability)"
    initdb -D "$out/pgdata" -U eggmail --auth=trust -E UTF8 --locale=C >/dev/null
    pg_ctl -D "$out/pgdata" -w -l "$out/postgres.log" -o "-p $pg_port -c listen_addresses=127.0.0.1 -c unix_socket_directories= -c max_connections=200" start >/dev/null
    pg_mode=local
  elif { [ "$want" = auto ] || [ "$want" = docker ]; } && command -v docker >/dev/null 2>&1; then
    echo "== PostgreSQL 17 in a container (default durability: fsync on, synchronous_commit on)"
    docker run -d --name "$pg_container" -p "127.0.0.1:$pg_port:5432" -e POSTGRES_USER=eggmail -e POSTGRES_PASSWORD=eggmail -e POSTGRES_DB=postgres \
      postgres:17 -c max_connections=200 >/dev/null
    pg_mode=docker
  else
    echo "== PostgreSQL: neither docker nor initdb/pg_ctl/psql found (or --postgres $want impossible): the PostgreSQL rows are skipped"
    return 0
  fi
  local i
  for i in $(seq 1 60); do
    if pg_sql postgres 'select 1' >/dev/null 2>&1; then break; fi
    sleep 1
    if [ "$i" = 60 ]; then echo "PostgreSQL did not become ready" >&2; return 1; fi
  done
  echo "PostgreSQL $(pg_sql postgres 'show server_version') on port $pg_port"
}

pg_sql() {
  if [ "$pg_mode" = docker ]; then
    docker exec -i "$pg_container" psql -U eggmail -d "$1" -v ON_ERROR_STOP=1 -q -At -c "$2"
  else
    PGPASSWORD=eggmail psql -h 127.0.0.1 -p "$pg_port" -U eggmail -d "$1" -v ON_ERROR_STOP=1 -q -At -c "$2"
  fi
}

start_postgres "$postgres"
pg_enabled=false
case "$pg_mode" in docker|local) pg_enabled=true ;; esac

run_one() {
  local name="$1" n="$2"; shift 2
  echo "== $name run $n"
  "${harness[@]}" "$@" --label "$name" --json "$out/${name}.run${n}.json" | tail -n 4
}

run_postgres() {
  local name="$1" n="$2" commit="$3"; shift 3
  local db options=""
  db="bench_$(echo "$name" | tr '-' '_')_${n}"
  [ -z "$commit" ] || options=";Options='-c synchronous_commit=${commit}'"
  pg_sql postgres "create database ${db}" >/dev/null
  EGGMAIL_BENCH_POSTGRES="Host=127.0.0.1;Port=${pg_port};Username=eggmail;Password=eggmail;Database=${db};Maximum Pool Size=64${options}" \
    run_one "$name" "$n" --backend postgres "$@"
  pg_sql postgres "drop database ${db} with (force)" >/dev/null
}

common=(--connections "$connections" --size "$size")
for n in $(seq 1 "$runs"); do
  run_one sqlite-off-full-ingest        "$n" --sync off    --history full      --phase ingest --messages "$messages" "${common[@]}"
  run_one sqlite-normal-full-ingest     "$n" --sync normal --history full      --phase ingest --messages "$messages" "${common[@]}"
  run_one sqlite-full-full-ingest       "$n" --sync full   --history full      --phase ingest --messages "$messages" "${common[@]}"
  run_one sqlite-off-statsonly-ingest   "$n" --sync off    --history statsonly --phase ingest --messages "$messages" "${common[@]}"
  run_one sqlite-full-statsonly-ingest  "$n" --sync full   --history statsonly --phase ingest --messages "$messages" "${common[@]}"
  run_one sqlite-off-full-delivery      "$n" --sync off    --history full      --phase both --messages "$delivery_messages" "${common[@]}"
  run_one sqlite-full-full-delivery     "$n" --sync full   --history full      --phase both --messages "$delivery_messages" "${common[@]}"
  if [ "$pg_enabled" = true ]; then
    run_postgres postgres-off-full-ingest       "$n" off --history full      --phase ingest --messages "$messages" "${common[@]}"
    run_postgres postgres-on-full-ingest        "$n" ""  --history full      --phase ingest --messages "$messages" "${common[@]}"
    run_postgres postgres-off-statsonly-ingest  "$n" off --history statsonly --phase ingest --messages "$messages" "${common[@]}"
    run_postgres postgres-on-statsonly-ingest   "$n" ""  --history statsonly --phase ingest --messages "$messages" "${common[@]}"
    run_postgres postgres-off-full-delivery     "$n" off --history full      --phase both --messages "$delivery_messages" "${common[@]}"
    run_postgres postgres-on-full-delivery      "$n" ""  --history full      --phase both --messages "$delivery_messages" "${common[@]}"
  fi
done

label="${BENCH_LABEL:-Local machine ($(uname -sm), $cores logical cores), load generator, server, sink and database on one machine; not a dedicated benchmark host}"
python3 bench/summarize-throughput.py "$out" "$label" > "$out/matrix.md"
[ "$pg_enabled" = true ] || echo "PostgreSQL rows were not measured: no container runtime and no local PostgreSQL binaries." >> "$out/matrix.md"
echo
cat "$out/matrix.md"
echo
echo "results: $out"
