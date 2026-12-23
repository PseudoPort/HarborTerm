#!/bin/sh
# Builds libopenconnect for the Mac with our patches, and then collects it with
# every library that it needs in target/openconnect/bin.
#
# The other libraries come from `brew install openconnect`. A second run only
# builds again when a patch or this script has changed.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
out=$here/../../target/openconnect
version=9.21
sum=5b32369467db6e5f317aa1ed12cfcbb81ed00bdbc765450b6bfcbdc300944a58

mkdir -p "$out/downloads"
out=$(cd "$out" && pwd)
built=$out/macos
stamp=$(cat "$here"/*.patch "$0" | shasum -a 256 | cut -d ' ' -f 1)

if [ "$(cat "$built/stamp" 2>/dev/null)" != "$stamp" ]; then
  tarball=$out/downloads/openconnect-$version.tar.gz
  if ! echo "$sum  $tarball" | shasum -a 256 -c - >/dev/null 2>&1; then
    curl -fsSL "https://www.infradead.org/openconnect/download/openconnect-$version.tar.gz" -o "$tarball"
    echo "$sum  $tarball" | shasum -a 256 -c - >/dev/null
  fi

  # Both folders hold nothing but the last result of this script.
  rm -rf "$out/source" "$built"
  mkdir -p "$out/source" "$built"
  tar -xf "$tarball" -C "$out/source"
  cd "$out/source/openconnect-$version"
  for patch in "$here"/*.patch; do
    patch -p1 -s <"$patch"
  done
  # Without this, make writes a new version text because the patched files are
  # newer, and the gateway would get to see "v9.21-unknown".
  touch version.c

  # Apple's own tools come first, because others on this Mac can have the same
  # names. The app never runs the vpnc-script, and nothing goes to the prefix.
  log=$built/build.log
  brew=$(brew --prefix)
  if ! (
    export PATH="/usr/bin:/bin:/usr/sbin:/sbin:$brew/bin"
    export MACOSX_DEPLOYMENT_TARGET="$(sw_vers -productVersion | cut -d . -f 1).0"
    ./configure --prefix=/usr/local --disable-dependency-tracking --disable-static \
      --disable-nls --without-stoken --without-libpcsclite --without-libpskc \
      --with-vpnc-script="$brew/etc/vpnc/vpnc-script" &&
      make -j "$(sysctl -n hw.ncpu)" libopenconnect.la
  ) >"$log" 2>&1; then
    tail -40 "$log"
    exit 1
  fi
  cp .libs/libopenconnect.5.dylib "$built/"
  echo "$stamp" >"$built/stamp"
fi

exec node "$here/collect-macos.mjs"
