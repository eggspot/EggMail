#!/usr/bin/env bash
set -uo pipefail

arguments_file=${1:?usage: run-planned.sh <file with one argument of soak.py per line>}
: "${BACKENDS:?}" "${LOAD_MINUTES:?}"
job_minutes=330
minutes_around_a_run=8
shortest_drain=5
longest_drain=30

started=$(date +%s)
read -r -a backends <<<"$BACKENDS"
mapfile -t common <"$arguments_file"
mkdir -p soak-results soak-logs
status=0

for index in "${!backends[@]}"; do
  backend=${backends[$index]}
  used=$(( ($(date +%s) - started) / 60 ))
  runs_after_this=$(( ${#backends[@]} - 1 - index ))
  kept_for_them=$(( runs_after_this * (LOAD_MINUTES + minutes_around_a_run + shortest_drain + 1) ))
  drain=$(( job_minutes - used - LOAD_MINUTES - minutes_around_a_run - kept_for_them ))
  [ "$drain" -le "$longest_drain" ] || drain=$longest_drain
  [ "$drain" -ge "$shortest_drain" ] || drain=$shortest_drain

  results=soak-results/$backend
  log=soak-logs/$backend.log
  echo "::group::soak $backend (the queue may take $drain min to drain)"
  bench/soak/run-soak.sh --skip-build "${common[@]}" --backend "$backend" --drain-timeout-min "$drain" --out "$results" 2>&1 | tee "$log"
  code=${PIPESTATUS[0]}
  echo "::endgroup::"
  [ "$code" -eq 0 ] || status=1

  if [ ! -s "$results/summary.md" ]; then
    mkdir -p "$results"
    {
      echo "## Soak $backend did not produce a summary (exit code $code)"
      echo
      echo "\`\`\`"
      tail -n 40 "$log"
      echo "\`\`\`"
    } > "$results/summary.md"
  fi
done

exit "$status"
