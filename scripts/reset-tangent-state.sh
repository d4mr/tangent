#!/bin/bash
# Reset Tangent's persisted model state in the dev profile — for recovering
# from fuzz runs / experiments that left spaces and tabs in a bad state.
#
#   scripts/reset-tangent-state.sh          # reset Tangent state + sessions
#   scripts/reset-tangent-state.sh --full   # nuke the ENTIRE dev profile
#
# Default mode removes (after backing up):
#   - TangentSpaces.json      (space registry — names/icons/themes/profiles)
#   - TangentNotes.json       (per-space notes)
#   - <profile>/Sessions/     (Chromium session restore — where stray
#                              about:blank tabs come back from)
#   - resets last_active_profiles -> ["Default"] in Local State
# and PRESERVES: cookies, history, logins, extensions state, saved tabs
# (SavedTabGroups DB), site data.
#
# --full moves the whole .dev-profile aside: complete factory reset.
# Everything goes to a timestamped backup dir, nothing is deleted.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
PROFILE_DIR="$PROJECT_ROOT/.dev-profile"
STAMP="$(date +%Y%m%d-%H%M%S)"
BACKUP_DIR="$PROJECT_ROOT/.dev-profile-backups/$STAMP"

if pgrep -f "out/Tangent/Chromium.app/Contents/MacOS/Chromium" >/dev/null; then
    echo "ERROR: Tangent is running — quit it first (state files are live)." >&2
    exit 1
fi

if [ ! -d "$PROFILE_DIR" ]; then
    echo "No dev profile at $PROFILE_DIR — nothing to reset."
    exit 0
fi

mkdir -p "$BACKUP_DIR"

if [ "${1:-}" = "--full" ]; then
    mv "$PROFILE_DIR" "$BACKUP_DIR/dev-profile"
    echo "FULL reset: entire dev profile moved to $BACKUP_DIR/dev-profile"
    echo "Next launch starts factory-fresh."
    exit 0
fi

moved=0
for f in "$PROFILE_DIR/TangentSpaces.json" "$PROFILE_DIR/TangentNotes.json"; do
    if [ -f "$f" ]; then
        mv "$f" "$BACKUP_DIR/"
        echo "reset: $(basename "$f")"
        moved=$((moved + 1))
    fi
done

# Session-restore state for every profile dir (Default, Profile 1, ...):
# the fuzzer's leftover tabs come back from here.
for sessions in "$PROFILE_DIR"/*/Sessions; do
    [ -d "$sessions" ] || continue
    profile_name="$(basename "$(dirname "$sessions")")"
    mkdir -p "$BACKUP_DIR/$profile_name"
    mv "$sessions" "$BACKUP_DIR/$profile_name/Sessions"
    echo "reset: $profile_name/Sessions"
    moved=$((moved + 1))
done

# Sanitize startup bookkeeping so only Default reopens (belt and braces —
# the in-code startup gate filters this anyway).
python3 - "$PROFILE_DIR/Local State" <<'EOF'
import json, sys
path = sys.argv[1]
try:
    with open(path) as f:
        state = json.load(f)
except FileNotFoundError:
    sys.exit(0)
profile = state.setdefault("profile", {})
if profile.get("last_active_profiles") != ["Default"]:
    profile["last_active_profiles"] = ["Default"]
    with open(path, "w") as f:
        json.dump(state, f)
    print("reset: Local State last_active_profiles -> ['Default']")
EOF

if [ "$moved" -eq 0 ]; then
    rmdir "$BACKUP_DIR" 2>/dev/null || true
    echo "Nothing to reset (already clean)."
else
    echo
    echo "Done. Backup: $BACKUP_DIR"
    echo "Preserved: cookies, history, logins, extensions, saved tabs."
    echo "Next launch: one Default space, fresh Landing."
fi
