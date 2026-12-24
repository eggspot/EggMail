#!/usr/bin/env bash
set -euo pipefail

target=${1:?usage: fuzz-target.sh <target> <seconds>}
seconds=${2:?usage: fuzz-target.sh <target> <seconds>}
case "$seconds" in '' | *[!0-9]*) echo "::error::the time must be a whole number of seconds, got '$seconds'"; exit 2 ;; esac

program=$PWD/any_target
chmod +x "$program"
mkdir -p findings grown-corpus
log=findings/libfuzzer.log
export EGGMAIL_FUZZ_TARGET=$target

inputs=()
for directory in "fuzz/corpus/$target" "fuzz/regressions/$target"; do
  if [ -d "$directory" ]; then inputs+=("$directory"); fi
done
limits=(-timeout=30 -max_len=65536 -malloc_limit_mb=2048 -rss_limit_mb=4096 -artifact_prefix=findings/)

if [ "${#inputs[@]}" -gt 0 ]; then
  echo "-- the inputs of the repository"
  "$program" -runs=0 "${limits[@]}" "${inputs[@]}"
fi

options=(-max_total_time="$seconds" -print_final_stats=1 "${limits[@]}")
if [ -f "fuzz/dictionaries/$target.dict" ]; then options+=(-dict="fuzz/dictionaries/$target.dict"); fi

echo "-- $seconds seconds of new inputs"
status=0
timeout --kill-after=15 $((seconds + 180)) "$program" "${options[@]}" grown-corpus "${inputs[@]}" >"$log" 2>&1 || status=$?
tail -n 200 "$log"

runs=$(sed -n 's/^stat::number_of_executed_units: *//p' "$log" | tail -n 1)
mapfile -t found < <(find findings -type f \( -name 'crash-*' -o -name 'timeout-*' -o -name 'oom-*' -o -name 'leak-*' \))
{
  echo "### $target"
  echo
  echo "$seconds s, ${runs:-?} inputs, exit status $status, ${#found[@]} findings"
} >> "${GITHUB_STEP_SUMMARY:-/dev/stdout}"

for finding in "${found[@]}"; do
  echo "-- again: $finding"
  timeout 40 "$program" "${limits[@]}" "$finding" || true
done

if [ "$status" -ne 0 ] || [ "${#found[@]}" -gt 0 ]; then
  echo "::error::$target has findings. Add each input to fuzz/regressions/$target/ together with a fix and a test (docs/security.md, Fuzzing)."
  exit 1
fi
