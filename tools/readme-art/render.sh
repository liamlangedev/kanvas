#!/usr/bin/env bash
# render.sh SRC_DIR OUT_DIR  -- rasterise every SVG at 2x with headless Chromium
set -euo pipefail
src="$1"; out="$2"; tmp="$(mktemp -d)"
for f in "$src"/*.svg; do
  n="$(basename "$f" .svg)"
  w=$(grep -o 'width="[0-9]*"' "$f" | head -1 | grep -o '[0-9]*')
  h=$(grep -o 'height="[0-9]*"' "$f" | head -1 | grep -o '[0-9]*')
  { echo '<!doctype html><html><body style="margin:0;background:#1d2021">'; cat "$f"; echo '</body></html>'; } > "$tmp/$n.html"
  chromium --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=2 \
    --window-size="$w,$h" --screenshot="$out/$n.png" "file://$tmp/$n.html" >/dev/null 2>&1
  echo "$n ${w}x${h}"
done
