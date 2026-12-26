#!/usr/bin/env bash
# Renders saveui/assets/icon/icon.svg into the PNG and ICO files the app
# and packages use. Needs rsvg-convert (librsvg) and ImageMagick.
# The outputs are committed; rerun this after changing the SVG.
set -euo pipefail
cd "$(dirname "$0")/../saveui/assets/icon"
for size in 16 24 32 48 64 128 256; do
  rsvg-convert -w "$size" -h "$size" icon.svg -o "icon-$size.png"
done
magick icon-16.png icon-24.png icon-32.png icon-48.png icon-64.png icon-128.png icon-256.png icon.ico
# Only icon.ico uses these sizes.
rm icon-16.png icon-24.png icon-48.png icon-64.png
