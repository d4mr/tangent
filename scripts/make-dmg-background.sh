#!/bin/bash
# Draws tangent-chromium/branding/dmg/background.jpg, the picture behind the
# icons in the disk image window, at 2x. Its 144 dpi tell Finder the size.
#
#   scripts/make-dmg-background.sh             write the picture
#   scripts/make-dmg-background.sh --preview F write F, a drawing of the whole
#                                              window with icons and labels
#
# The picture is committed. Run this after changing
# tangent-chromium/branding/src/dmg/make-background.swift.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SOURCE="$ROOT/tangent-chromium/branding/src/dmg/make-background.swift"
OUTPUT="$ROOT/tangent-chromium/branding/dmg/background.jpg"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/tangent-dmg-background.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

if [ "${1:-}" = "--preview" ]; then
    [ "$#" -eq 2 ] || { echo "usage: $0 --preview <out.png>" >&2; exit 2; }
    xcrun swift "$SOURCE" 2 "$2" \
        "$ROOT/tangent-chromium/branding/theme/tangent/product_logo_256.png" Tangent
    echo "Wrote $2"
    exit 0
fi
[ "$#" -eq 0 ] || { echo "usage: $0 [--preview <out.png>]" >&2; exit 2; }

xcrun swift "$SOURCE" 2 "$WORK/background.png"
mkdir -p "$(dirname "$OUTPUT")"
sips -s format jpeg -s formatOptions 92 "$WORK/background.png" --out "$OUTPUT" >/dev/null
echo "Wrote $OUTPUT"
