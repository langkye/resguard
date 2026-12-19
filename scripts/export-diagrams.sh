#!/usr/bin/env bash
# 把 docs/assets/diagrams/how-it-works-*.svg 导出为 2x 位图（1760px 宽），
# 写到 docs/assets/ 下同名 .png，供 README 的 <picture> 引用。
# 优先用 rsvg-convert（librsvg，Debian/Ubuntu 装 librsvg2-bin、macOS 装 librsvg）；
# 没有时回退到本机的 Chrome/Chromium 无头渲染。结果应为 1760x1088。
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
src_dir="$root/docs/assets/diagrams"
out_dir="$root/docs/assets"
width=1760
height=1088

svgs=("$src_dir"/how-it-works-*.svg)
if [ ! -e "${svgs[0]}" ]; then
  echo "error: no how-it-works-*.svg under $src_dir" >&2
  exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

render_rsvg() {
  local svg out
  for svg in "${svgs[@]}"; do
    out="$out_dir/$(basename "${svg%.svg}").png"
    rsvg-convert -w "$width" -h "$height" -o "$out" "$svg"
    echo "rsvg-convert: $out"
  done
}

render_chrome() {
  local chrome="" candidate
  for candidate in \
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
    "/usr/bin/chromium-browser" "/usr/bin/chromium" "/usr/bin/google-chrome"; do
    if [ -x "$candidate" ]; then chrome="$candidate"; break; fi
  done
  if [ -z "$chrome" ] && command -v google-chrome >/dev/null 2>&1; then
    chrome="$(command -v google-chrome)"
  fi
  if [ -z "$chrome" ]; then
    echo "error: need rsvg-convert (librsvg) or Chrome/Chromium" >&2
    exit 1
  fi
  local svg out html
  for svg in "${svgs[@]}"; do
    out="$out_dir/$(basename "${svg%.svg}").png"
    html="$tmp/$(basename "${svg%.svg}").html"
    python3 - "$svg" "$html" "$width" "$height" <<'PY'
import pathlib, sys
svg, html, w, h = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
text = pathlib.Path(svg).read_text(encoding="utf-8")
body = text[text.index("<svg"):]
pathlib.Path(html).write_text(
    '<!doctype html><meta charset="utf-8">'
    f'<style>html,body{{margin:0;padding:0}}svg{{display:block;width:{w}px;height:{h}px}}</style>'
    + body,
    encoding="utf-8")
PY
    "$chrome" --headless=new --disable-gpu --no-first-run --hide-scrollbars \
      --user-data-dir="$tmp/profile" --force-device-scale-factor=1 \
      --window-size="$width,$height" --screenshot="$out" "file://$html" >/dev/null 2>&1
    [ -s "$out" ] || { echo "error: chrome produced nothing for $svg" >&2; exit 1; }
    echo "chrome: $out"
  done
}

if command -v rsvg-convert >/dev/null 2>&1; then
  render_rsvg
else
  render_chrome
fi
