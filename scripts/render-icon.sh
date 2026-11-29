#!/usr/bin/env bash
# Renders saveui/assets/icon/icon.svg into the PNG, ICO and raw RGBA files the
# app and packages use. Needs rsvg-convert (librsvg) and ImageMagick.
# The outputs are committed; rerun this after changing the SVG.
set -euo pipefail
cd "$(dirname "$0")/../saveui/assets/icon"
for size in 16 24 32 48 64 128 256; do
  rsvg-convert -w "$size" -h "$size" icon.svg -o "icon-$size.png"
done
magick icon-16.png icon-24.png icon-32.png icon-48.png icon-64.png icon-128.png icon-256.png icon.ico
# Raw 8-bit RGBA for the window and tray icons, so the app needs no image decoder.
for size in 32 128; do
  magick "icon-$size.png" -depth 8 "rgba:icon-$size.rgba"
done
