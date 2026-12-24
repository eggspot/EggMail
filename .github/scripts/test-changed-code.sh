#!/usr/bin/env bash
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
script=$here/changed-code.sh
work=$(mktemp -d "${TMPDIR:-/tmp}/changed-code.XXXXXX")
trap 'cd /; rm -rf "$work"' EXIT
failures=0

while IFS= read -r name; do
  case $name in
    GITHUB_* | GIT_* | RUNNER_* | CI) unset "$name" ;;
  esac
done < <(compgen -e)
mkdir -p "$work/home"
export HOME="$work/home" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

changed_code() {
  local event=$1
  shift
  GITHUB_EVENT_NAME=$event "$script" "$@"
}

expect() {
  if [ "$1" = "$3" ]; then
    echo "ok   $2 -> $3"
  else
    echo "FAIL $2: expected $1, got $3"
    failures=$((failures + 1))
  fi
}

new_repo() {
  cd "$work"
  git init -q -b main "$1"
  cd "$1"
  mkdir docs src
  echo a >docs/a.md
  echo o >docs/operations.md
  echo p >docs/api.md
  echo x >src/x.rs
  git add .
  git commit -qm base
}

new_repo origin
base=$(git rev-parse HEAD)
cd "$work"
git clone -q --depth=1 "file://$work/origin" pr
cd pr

echo b >>docs/a.md
echo r >README.md
echo y >docs/img.png
mkdir -p .github
echo f >.github/FUNDING.yml
git add .
git commit -qm docs
expect false "documentation only" "$(changed_code pull_request "$base")"

echo c >>docs/operations.md
git commit -qam "operations guide"
expect true "docs/operations.md is read by tests, so it counts as code" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~1

echo c >>docs/api.md
git commit -qam "API reference"
expect true "docs/api.md is read by tests, so it counts as code" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~1

mkdir -p webmail/src dashboard/src/api web-shared/ui
echo w | tee webmail/src/w.ts dashboard/src/d.ts web-shared/ui/u.ts >/dev/null
git add .
git commit -qm "web apps"
expect web "documentation and the web apps" "$(changed_code pull_request "$base")"

echo c >>src/x.rs
git commit -qam "web apps and server"
expect true "the web apps plus a source file of the server" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~1

echo t >dashboard/src/api/types.ts
git add .
git commit -qm "wire types"
expect true "the wire types are read by tests of the server, so they count as its code" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~2

echo c >>src/x.rs
git commit -qam code
expect true "documentation plus a source file" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~1

mkdir -p .github/workflows
echo w >.github/workflows/ci.yml
git add .
git commit -qm workflow
expect true "a workflow file" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~1

git mv src/x.rs docs/x.md
git commit -qm "move source into docs"
expect true "a source file renamed into docs/ (the removal of code is seen)" "$(changed_code pull_request "$base")"
git reset -q --hard HEAD~1

expect true "no base given" "$(changed_code pull_request)"
expect true "a base that cannot be fetched" "$(changed_code pull_request 0000000000000000000000000000000000000001)"
expect true "a push is never skipped" "$(changed_code push "$base")"

new_repo merged
git switch -q -c feature
echo b >>docs/a.md
git commit -qam "docs only"
git switch -q main
echo changed >>src/x.rs
git commit -qam "code on main"
git switch -q -c merge-ref
git merge -q --no-ff -m "merge of the pull request" feature
expect false "documentation-only pull request whose base moved on with code" "$(changed_code pull_request 0000000000000000000000000000000000000001)"

git switch -q feature
echo y >src/y.rs
git add src/y.rs
git commit -qm "code in the pull request"
git switch -q main
git switch -q -c merge-ref2
git merge -q --no-ff -m "merge of the pull request" feature
expect true "a pull request with code, merged" "$(changed_code pull_request 0000000000000000000000000000000000000001)"

[ "$failures" -eq 0 ]
