#!/bin/sh
# Regenerate the macOS icon from the SVG used by the app.
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
setdir="$tmp/CefiroTerminal.iconset"
mkdir "$setdir"
swiftc scripts/svg2png.swift -o "$tmp/render"
for size in 16 32 128 256 512; do
  "$tmp/render" assets/icon.svg "$setdir/icon_${size}x${size}.png" "$size"
  "$tmp/render" assets/icon.svg "$setdir/icon_${size}x${size}@2x.png" "$((size*2))"
done
iconutil -c icns "$setdir" -o assets/CefiroTerminal.icns
