#!/bin/bash
# Symlink Tangent's C++ (tracked in this repo at tangent-chromium/) into the
# Chromium checkout at chromium/src/tangent, where the build expects it.
#
# Chromium's own git repo lives at chromium/src/.git, so our code can't be
# committed there directly — it lives in the outer repo and is linked in.
#
# Run once after ./scripts/fetch-chromium.sh, before ./scripts/build-chromium.sh.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
SRC="$PROJECT_ROOT/tangent-chromium"
DEST="$PROJECT_ROOT/chromium/src/tangent"

if [ ! -d "$PROJECT_ROOT/chromium/src" ]; then
    echo "ERROR: chromium/src not found. Run ./scripts/fetch-chromium.sh first." >&2
    exit 1
fi

# Replace an existing Tangent symlink, but never recursively delete an
# unexpected real checkout at the destination.
if [ -L "$DEST" ]; then
    rm "$DEST"
elif [ -e "$DEST" ]; then
    echo "ERROR: refusing to replace non-symlink path: $DEST" >&2
    exit 1
fi
ln -s "../../tangent-chromium" "$DEST"
echo "Linked chromium/src/tangent -> tangent-chromium"

# Apply the surgical edits to stock Chromium files (idempotent).
python3 "$SRC/patches/apply-wiring.py" "$PROJECT_ROOT/chromium/src"
echo "Applied wiring patches. Next: ./scripts/build-chromium.sh chrome"
