#!/bin/sh
# Starts the finished Mac app without Homebrew, and with a data folder of its
# own, so it leaves your hosts alone.
#
#   tools/test-package/macos.sh target/release/bundle/macos/HarborTerm.app
set -eu

app=$1
data=$(mktemp -d)

codesign --verify --deep --strict "$app"
echo "Fine: the signature fits the files"

for file in "$app"/Contents/MacOS/* "$app"/Contents/Frameworks/*; do
  if otool -L "$file" | tail -n +2 | grep -v "/usr/lib/\|/System/\|@loader_path/\|@rpath/"; then
    echo "Wrong: $file needs a library that other Macs do not have"
    exit 1
  fi
done
echo "Fine: everything that the app needs is in it"

rules='(version 1) (allow default)
(deny file-read* file-map-executable (subpath "/opt/homebrew") (subpath "/usr/local"))'
HARBORTERM_DATA=$data sandbox-exec -p "$rules" "$app/Contents/MacOS/harborterm-desktop" &
program=$!
sleep 10
if ! kill -0 "$program" || ! [ -s "$data/hosts.db" ]; then
  echo "Wrong: the app does not stay open"
  exit 1
fi
kill "$program"
echo "Fine: the app starts without Homebrew"
