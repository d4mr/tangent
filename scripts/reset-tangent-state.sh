#!/bin/bash
# Reset Tangent's persisted model state in the dev profile — for recovering
# from fuzz runs / experiments that left spaces and tabs in a bad state.
#
#   scripts/reset-tangent-state.sh           # reset notes + sessions
#   scripts/reset-tangent-state.sh --catalog # also reset the space catalog
#   scripts/reset-tangent-state.sh --full    # move the ENTIRE dev profile aside
#
# Default mode removes (after backing up):
#   - TangentNotes.json       (per-space notes)
#   - <profile>/Sessions/     (Chromium session restore — where stray
#                              about:blank tabs come back from)
#   - resets last_active_profiles -> ["Default"] in Local State
# and PRESERVES: TangentSpaces.json, cookies, history, logins, extensions
# state, saved tabs (SavedTabGroups DB), site data. The space catalog is part
# of that saved-tab guarantee: its UUIDs are how the preserved folders remain
# reachable.
#
# --catalog additionally moves TangentSpaces.json. Saved rows remain in the
# BookmarkModel but are unreachable until that catalog backup is restored.
# --full moves the whole .dev-profile aside: complete factory reset.
# Everything goes to a timestamped backup dir, nothing is deleted.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
PROFILE_DIR="${TANGENT_RESET_PROFILE_DIR:-$PROJECT_ROOT/.dev-profile}"
STAMP="$(date +%Y%m%d-%H%M%S)"
BACKUP_ROOT="${TANGENT_RESET_BACKUP_ROOT:-$PROJECT_ROOT/.dev-profile-backups}"
BACKUP_DIR="$BACKUP_ROOT/$STAMP"

if pgrep -f "out/Tangent/Chromium.app/Contents/MacOS/Chromium" >/dev/null; then
    echo "ERROR: Tangent is running — quit it first (state files are live)." >&2
    exit 1
fi

if [ ! -d "$PROFILE_DIR" ]; then
    echo "No dev profile at $PROFILE_DIR — nothing to reset."
    exit 0
fi

mode="${1:-}"
if [ -n "$mode" ] && [ "$mode" != "--catalog" ] && [ "$mode" != "--full" ]; then
    echo "Usage: $0 [--catalog|--full]" >&2
    exit 2
fi

mkdir -p "$BACKUP_DIR"

if [ "$mode" = "--full" ]; then
    mv "$PROFILE_DIR" "$BACKUP_DIR/dev-profile"
    echo "FULL reset: entire dev profile moved to $BACKUP_DIR/dev-profile"
    echo "Next launch starts factory-fresh."
    exit 0
fi

moved=0
state_files=("$PROFILE_DIR/TangentNotes.json")
if [ "$mode" = "--catalog" ]; then
    state_files+=("$PROFILE_DIR/TangentSpaces.json")
fi
for f in "${state_files[@]}"; do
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
    if [ "$mode" = "--catalog" ]; then
        echo "WARNING: saved-tab rows were preserved, but their space UUIDs"
        echo "are unreachable until TangentSpaces.json is restored from backup."
        echo "Next launch: one Default space, fresh Landing."
    else
        echo "Preserved: space catalog, cookies, history, logins, extensions,"
        echo "saved tabs, and the UUID links that make saved tabs reachable."
        echo "Next launch: existing spaces with fresh sessions."
    fi
fi
