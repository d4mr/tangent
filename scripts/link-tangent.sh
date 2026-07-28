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
CHROMIUM_SRC="$PROJECT_ROOT/chromium/src"

if [ ! -d "$CHROMIUM_SRC" ]; then
    echo "ERROR: chromium/src not found. Run ./scripts/fetch-chromium.sh first." >&2
    exit 1
fi

# link_into <path-under-chromium-src> <relative-target>
#
# Replaces an existing Tangent symlink, but never recursively deletes an
# unexpected real checkout at the destination. The target is relative so the
# link survives the tree being moved or copied.
link_into() {
    local dest="$CHROMIUM_SRC/$1"
    local target="$2"

    if [ -L "$dest" ]; then
        rm "$dest"
    elif [ -e "$dest" ]; then
        echo "ERROR: refusing to replace non-symlink path: $dest" >&2
        exit 1
    fi
    mkdir -p "$(dirname "$dest")"
    ln -s "$target" "$dest"
    echo "  chromium/src/$1 -> ${target##*../}"
}

echo "Linking Tangent source:"
link_into "tangent" "../../tangent-chromium"

# Branding. Chromium resolves every branded asset through
# `branding_path_component = "tangent"`, which means literal directories named
# `tangent` at four fixed locations. Symlinks rather than overwriting
# chrome/app/theme/chromium/ because binary assets committed into the Chromium
# checkout fight every rebase, and because branding then keeps exactly one
# owner. See tangent-chromium/branding/README.md.
echo "Linking Tangent branding:"
link_into "chrome/app/theme/tangent" \
    "../../../../../tangent-chromium/branding/theme/tangent"
link_into "chrome/app/theme/default_100_percent/tangent" \
    "../../../../../../tangent-chromium/branding/theme/default_100_percent/tangent"
link_into "chrome/app/theme/default_200_percent/tangent" \
    "../../../../../../tangent-chromium/branding/theme/default_200_percent/tangent"
link_into "components/vector_icons/tangent" \
    "../../../../tangent-chromium/branding/vector_icons/tangent"

# A dangling branding symlink fails deep inside grit with an unhelpful message,
# so surface it here instead.
for probe in \
    "chrome/app/theme/tangent/BRANDING" \
    "chrome/app/theme/default_100_percent/tangent/product_logo_32.png" \
    "chrome/app/theme/default_200_percent/tangent/product_logo_32.png" \
    "components/vector_icons/tangent/product.icon"; do
    if [ ! -e "$CHROMIUM_SRC/$probe" ]; then
        echo "ERROR: branding link resolves to nothing: $probe" >&2
        echo "       Run ./scripts/make-icons.py --verify to see what is missing." >&2
        exit 1
    fi
done

# Apply the surgical edits to stock Chromium files (idempotent).
python3 "$SRC/patches/apply-wiring.py" "$PROJECT_ROOT/chromium/src"
echo "Applied wiring patches. Next: ./scripts/build-chromium.sh chrome"
