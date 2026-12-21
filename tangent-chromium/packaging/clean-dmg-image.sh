#!/bin/bash
# Finishes an uncompressed disk image while it can still be written: removes
# Finder information from every file, and dates the picture's record.
#
# Chromium's pkg-dmg builds a read-only image with `hdiutil makehybrid`. On
# macOS 27 that tool gives every file, folder and link a com.apple.FinderInfo
# attribute that holds only an unset icon position. A strict signature check
# counts that attribute as content that is not signed and refuses the app, in
# the image and in every copy dragged out of it. Gatekeeper accepts the app
# either way, so the fault is silent for a person and loud for a tool.
#
# The volume's own folder keeps its Finder information: that is where the
# "this volume has its own icon" flag lives.
#
# The picture behind the icons is found by the volume's name and creation date,
# and the volume exists only now: date-dmg-picture.py, which stands next to
# this script, has the details.
#
# Usage: clean-dmg-image.sh IMAGE
#   IMAGE is the uncompressed image from makehybrid. It is changed in place,
#   before pkg-dmg compresses it and before anything is signed.
set -euo pipefail

[ "$#" -eq 1 ] || { echo "usage: $0 IMAGE" >&2; exit 64; }
image="$1"
[ -f "$image" ] || { echo "ERROR: no disk image at $image" >&2; exit 1; }

mount_point="$(mktemp -d "${TMPDIR:-/tmp}/tangent-dmg-clean.XXXXXX")"
attached=0
cleanup() {
    if [ "$attached" -eq 1 ]; then
        hdiutil detach "$mount_point" -force >/dev/null 2>&1 || true
    fi
    rmdir "$mount_point" 2>/dev/null || true
}
trap cleanup EXIT

hdiutil attach -readwrite -nobrowse -noverify -noautofsck \
    -mountpoint "$mount_point" "$image" >/dev/null
attached=1

# Before the clearing, so whatever writing leaves on the file goes with it.
python3 "$(dirname "$0")/date-dmg-picture.py" "$mount_point/.DS_Store" "$mount_point"

# Entries below the volume's own folder that carry the attribute, NUL-separated.
marked() {
    find "$mount_point" -mindepth 1 -print0 | while IFS= read -r -d '' entry; do
        if xattr -s "$entry" 2>/dev/null | grep -Fxq com.apple.FinderInfo; then
            printf '%s\0' "$entry"
        fi
    done
}

before="$(marked | tr -cd '\0' | wc -c | tr -d ' ')"
if [ "$before" -gt 0 ]; then
    marked | xargs -0 xattr -s -d com.apple.FinderInfo
fi
after="$(marked | tr -cd '\0' | wc -c | tr -d ' ')"
[ "$after" -eq 0 ] || {
    echo "ERROR: $after entries of the disk image still carry Finder information" >&2
    exit 1
}

hdiutil detach "$mount_point" >/dev/null
attached=0
echo "Removed Finder information from $before entries of the disk image"
