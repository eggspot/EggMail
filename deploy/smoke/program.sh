#!/usr/bin/env bash
set -euo pipefail

folder=${1:?usage: program.sh <unpacked download> <program> <expected version>}
name=${2:?usage: program.sh <unpacked download> <program> <expected version>}
expected=${3:?usage: program.sh <unpacked download> <program> <expected version>}
here=$(cd "$(dirname "$0")" && pwd)
python=$(command -v python3 || command -v python)

cd "$folder"
log=$PWD/smoke.log
data=smoke-data
mkdir "$data"
program=./$name

cleanup() {
  status=$?
  if [ "$status" -ne 0 ]; then
    echo "::group::log of the server"
    tail -n 80 "$log" 2>/dev/null || true
    echo "::endgroup::"
  fi
  if [ -n "${server:-}" ]; then kill -9 "$server" 2>/dev/null || true; fi
}
trap cleanup EXIT

echo "-- --version"
[ "$("$program" --version)" = "$expected" ] || { echo "::error::the program does not say it is $expected"; exit 1; }

echo "-- --healthcheck without a server fails cleanly"
code=0
"$program" --healthcheck || code=$?
[ "$code" -eq 1 ] || { echo "::error::--healthcheck without a server exited $code, expected 1"; exit 1; }

export Sqlite__DataDirectory=$data Dns__Servers__0=127.0.0.1:5300 Delivery__RemotePort=2500 Delivery__AllowPrivateMxAddresses=true
start() {
  "$program" serve >>"$log" 2>&1 &
  server=$!
  for _ in $(seq 1 60); do
    if curl -fsS http://127.0.0.1:8080/healthz >/dev/null 2>&1; then return; fi
    kill -0 "$server" 2>/dev/null || { echo "::error::the server ended"; exit 1; }
    sleep 1
  done
  echo "::error::the server is not healthy after 60 s"
  exit 1
}

echo "-- the server starts with nothing but a data directory, and answers with both web apps"
start
"$program" --healthcheck
for page in / /mail/; do
  curl -fsS "http://127.0.0.1:8080$page" | grep -qi '<!doctype html' || { echo "::error::$page is not a web page"; exit 1; }
done

echo "-- end to end: sign in, a domain, SMTP, the API, HTTPS, delivery"
password=$("$python" "$here/smoke.py" --print-generated-password <"$log")
"$python" "$here/smoke.py" --api http://127.0.0.1:8080 --smtp-host 127.0.0.1 --smtp-port 5587 --smtps-port 4465 --https-port 8443 \
  --api-send --expect-self-signed --tenant-marker create --admin-user admin --admin-password "$password" --expect-backend sqlite --timeout 90

case "$(uname -s)" in
  Linux | Darwin)
    echo "-- it stops when asked, with exit code 0"
    kill -TERM "$server"
    code=0
    wait "$server" || code=$?
    [ "$code" -eq 0 ] || { echo "::error::the server ended with $code"; exit 1; }
    ;;
  *)
    kill -9 "$server"
    wait "$server" 2>/dev/null || true
    ;;
esac

echo "-- started again, everything is still there"
start
"$python" "$here/smoke.py" --api http://127.0.0.1:8080 --admin-user admin --admin-password "${password}-Changed-1" --expect-backend sqlite \
  --tenant-marker assert --stop-after signin
