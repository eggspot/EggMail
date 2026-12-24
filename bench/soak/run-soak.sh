#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"

skip_build=false
backend=sqlite
has_out=false
passthrough=()
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)
      echo "bench/soak/run-soak.sh [--skip-build] [options of soak.py]: builds the server and the load tools, then runs the soak (docs/soak.md)"
      echo "  --skip-build   use the programs an earlier run built"
      echo
      exec python3 bench/soak/soak.py --help
      ;;
    --skip-build) skip_build=true ;;
    --out) has_out=true; passthrough+=("$1" "$2"); shift ;;
    --backend) backend="$2"; passthrough+=("$1" "$2"); shift ;;
    *) passthrough+=("$1") ;;
  esac
  shift
done
if [ "$has_out" = false ]; then
  passthrough+=(--out "artifacts/soak/results/$(date -u +%Y%m%dT%H%M%SZ)-$backend")
fi

ulimit -n 10240 2>/dev/null || echo "warning: could not raise the open file limit (ulimit -n is $(ulimit -n))" >&2

python3 bench/soak/evaluate.py --self-test >/dev/null || { echo "bench/soak/evaluate.py --self-test failed" >&2; exit 2; }
python3 bench/soak/plan.py --self-test >/dev/null || { echo "bench/soak/plan.py --self-test failed" >&2; exit 2; }

if [ "$skip_build" = false ] || [ ! -e target/release/mta ] || [ ! -e target/release/mta-tools ]; then
  cargo build --release --locked -p eggmail-server -p eggmail-bench --bin mta --bin mta-tools
fi

exec python3 bench/soak/soak.py "${passthrough[@]}"
