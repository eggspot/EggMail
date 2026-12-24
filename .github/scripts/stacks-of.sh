#!/usr/bin/env bash
set -uo pipefail
pid=$1
if [ "$(uname)" = Darwin ]; then
  sample "$pid" 1 -mayDie
else
  command -v gdb > /dev/null || sudo apt-get install -qq -y gdb > /dev/null
  sudo gdb -p "$pid" -batch -ex 'thread apply all backtrace 30'
fi
