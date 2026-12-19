#!/bin/bash
# Draws tangent-chromium/branding/dmg/background.tiff, the picture behind the
# icons in the disk image window, at 1x and 2x in one file.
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
OUTPUT="$ROOT/tangent-chromium/branding/dmg/background.tiff"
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

xcrun swift "$SOURCE" 1 "$WORK/background.png"
xcrun swift "$SOURCE" 2 "$WORK/background@2x.png"
mkdir -p "$(dirname "$OUTPUT")"
tiffutil -cathidpicheck "$WORK/background.png" "$WORK/background@2x.png" \
    -out "$WORK/background.tiff"
tiffutil -lzw "$WORK/background.tiff" -out "$OUTPUT"
echo "Wrote $OUTPUT"
