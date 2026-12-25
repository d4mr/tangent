#!/bin/bash
# Use the library people get and a real, nonactivating Metal surface.
# Build it first: ./scripts/build-ui.sh --profile ship
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
secant=../secant
work="$(mktemp -d "${TMPDIR:-/tmp}/tangent-metal.XXXXXXXX")"
trap 'rm -rf "$work"' EXIT
mkdir "$work/Libraries"
cp tangent-ui/target/ship/libtangent_ui.dylib "$work/Libraries/"
clang++ -std=c++20 -O2 -fobjc-arc -Itangent-ui/include -I"$secant/examples" \
    -framework Cocoa -framework QuartzCore -framework CoreGraphics \
    scripts/bench-sidebar-metal.mm "$work/Libraries/libtangent_ui.dylib" -o "$work/sidebar"
SECANT_OFFSCREEN_DISPLAY="$(python3 scripts/lib/offscreen_display.py)"
export SECANT_OFFSCREEN_DISPLAY
if ! TANGENT_TRACE_PRESENT=1 "$work/sidebar" "${1:-182}" 2>"$work/trace"; then
    tail -12 "$work/trace" >&2
    exit 1
fi
if [[ -n "${TANGENT_TRACE_FILE:-}" ]]; then cp "$work/trace" "$TANGENT_TRACE_FILE"; fi
# CGVirtualDisplay can report zero presentedTime for every drawable.
# Measure submissions explicitly. This cannot measure physical display FPS.
python3 scripts/scroll-frames.py --submissions "$work/trace"
