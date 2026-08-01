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
#   - resets last_active_profiles -> ["Default"] in Local State after saving an
#     exact, durable Local State backup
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
BACKUP_DIR=""

# Refuse only when the profile THIS RUN would rewrite is the one a live
# browser has open. `run-tangent.sh` passes it as --user-data-dir, so the
# running instance names its own profile and the match is exact.
#
# A Tangent with another profile open does not matter, and
# reset_tangent_state_test may run beside a live session.
#
# Kept as a pure text predicate over command lines so the self-test below can
# prove BOTH directions without needing a real browser process.
profile_dir_is_open_in() {  # $1 = profile dir; command lines on stdin
    grep -qF -- "--user-data-dir=$1"
}

running_command_lines() {
    local pid
    pgrep -f "out/Tangent/Tangent.app/Contents/MacOS/Tangent" 2>/dev/null |
        while read -r pid; do
            [ -n "$pid" ] || continue
            ps -o command= -p "$pid" 2>/dev/null || true
        done
}

reserve_backup_dir() {
    local root="$1"
    local stamp="$2"
    mkdir -p "$root"
    mktemp -d "$root/$stamp.XXXXXX"
}

run_backup_reservation_self_test() {
    local test_root
    test_root="$(mktemp -d "${TMPDIR:-/tmp}/tangent-reset-reservation.XXXXXX")"
    local first
    local second
    first="$(reserve_backup_dir "$test_root/backups" "20000101-000000")"
    second="$(reserve_backup_dir "$test_root/backups" "20000101-000000")"
    if [ "$first" = "$second" ] || [ ! -d "$first" ] || [ ! -d "$second" ]; then
        echo "FAIL: same-second resets did not reserve distinct backup directories" >&2
        return 1
    fi
    rmdir "$first" "$second" "$test_root/backups" "$test_root"
    echo "PASS: same-second resets reserve distinct non-overwriting backup directories"

    # The live-profile guard, both directions. A guard that only ever answers
    # "no" is indistinguishable from no guard at all, so prove it fires.
    if printf '%s\n' "/x/Tangent --user-data-dir=/tmp/other --foo" |
        profile_dir_is_open_in "/tmp/mine"; then
        echo "FAIL: live-profile guard fired for an unrelated profile" >&2
        return 1
    fi
    if ! printf '%s\n' "/x/Tangent --user-data-dir=/tmp/mine --foo" |
        profile_dir_is_open_in "/tmp/mine"; then
        echo "FAIL: live-profile guard missed the profile it was given" >&2
        return 1
    fi
    echo "PASS: live-profile guard fires for its own profile and no other"
}

if [ "${1:-}" = "--self-test" ]; then
    [ "$#" -eq 1 ] || {
        echo "ERROR: --self-test accepts no other arguments" >&2
        exit 2
    }
    run_backup_reservation_self_test
    exit $?
fi

if running_command_lines | profile_dir_is_open_in "$PROFILE_DIR"; then
    echo "ERROR: Tangent has $PROFILE_DIR open — quit it first" \
         "(those state files are live)." >&2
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

BACKUP_DIR="$(reserve_backup_dir "$BACKUP_ROOT" "$STAMP")"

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
# the in-code startup gate filters this anyway). Local State is profile-wide
# Chromium state, so the exact original bytes are durably backed up before an
# atomic replacement. At every interruption point either the original is still
# live or that complete receipt can be copied back.
python3 - "$PROFILE_DIR/Local State" "$BACKUP_DIR/Local State" <<'EOF'
import json
import os
import stat
import sys
import tempfile

path, backup = sys.argv[1:]
try:
    with open(path, "rb") as file:
        original = file.read()
except FileNotFoundError:
    sys.exit(0)
state = json.loads(original)
profile = state.setdefault("profile", {})
if profile.get("last_active_profiles") != ["Default"]:
    profile["last_active_profiles"] = ["Default"]
    original_mode = stat.S_IMODE(os.stat(path).st_mode)

    # O_EXCL refuses to overwrite a receipt if two resets share a timestamp.
    backup_fd = os.open(
        backup, os.O_WRONLY | os.O_CREAT | os.O_EXCL, original_mode
    )
    with os.fdopen(backup_fd, "wb") as file:
        file.write(original)
        file.flush()
        os.fsync(file.fileno())
    backup_dir_fd = os.open(os.path.dirname(backup), os.O_RDONLY)
    try:
        os.fsync(backup_dir_fd)
    finally:
        os.close(backup_dir_fd)

    replacement = json.dumps(state).encode()
    temporary_fd, temporary = tempfile.mkstemp(
        prefix=".Local State.", dir=os.path.dirname(path)
    )
    try:
        os.fchmod(temporary_fd, original_mode)
        temporary_file = os.fdopen(temporary_fd, "wb")
        temporary_fd = -1
        with temporary_file as file:
            file.write(replacement)
            file.flush()
            os.fsync(file.fileno())
        os.replace(temporary, path)
        profile_dir_fd = os.open(os.path.dirname(path), os.O_RDONLY)
        try:
            os.fsync(profile_dir_fd)
        finally:
            os.close(profile_dir_fd)
    finally:
        if temporary_fd >= 0:
            os.close(temporary_fd)
        try:
            os.unlink(temporary)
        except FileNotFoundError:
            pass
    print("reset: Local State last_active_profiles -> ['Default']")
EOF
if [ -f "$BACKUP_DIR/Local State" ]; then
    moved=$((moved + 1))
fi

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
