#!/usr/bin/env bash
set -euo pipefail

version=${1:?usage: package-program.sh <version> <platform> <program> <web apps> <notices> <output directory>}
platform=${2:?}
program=${3:?}
web_apps=${4:?}
notices=${5:?}
out=${6:?}

name=eggmail-$version-$platform
folder=$out/$name
mkdir -p "$folder/wwwroot"
cp "$program" "$folder/"
cp -R "$web_apps/dashboard/dist/." "$folder/wwwroot/"
cp -R "$web_apps/webmail/dist" "$folder/wwwroot/mail"
cp LICENSE-MIT LICENSE-APACHE "$notices" "$folder/"

shown=$("$folder/$(basename "$program")" --version)
[ "$shown" = "$version" ] || { echo "::error::the program says it is version '$shown', expected '$version'"; exit 1; }

cd "$out"
case "$platform" in
  windows-*) 7z a -bso0 "$name.zip" "$name" ;;
  *) tar -czf "$name.tar.gz" "$name" ;;
esac
ls -l "$name".*
