#!/bin/bash
# What a Nightly must pass before scripts/package-release.sh packages it.
#
# A Nightly goes out often, to people who chose to run unreleased builds, and
# is replaced by the next one. So this is the part of scripts/test-all.sh
# that guards their data and where their tabs end up, and that finishes in
# minutes: the sync checks, every native sync test, and the browser tests of
# tab and window routing with the rare states. Stable still needs all of
# scripts/test-all.sh.
#
# Each of them leaves a mark in the build snapshot when it passes. A snapshot
# that holds exactly the committed code is used again, and what has passed on
# it doesn't run again. So run this before packaging, and after a failure run
# it once more: only what is missing runs. The first failure ends the rest.
#
# Like test-all.sh, never run this while the app has the GPUI dylib mmapped.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
targets=(chrome tangent_sync_unittests tangent_browser_tests)

work="$(mktemp -d "${TMPDIR:-/tmp}/tangent-nightly-tests.XXXXXX")"
lanes=()
finish() {
    local pid
    for pid in ${lanes[@]+"${lanes[@]}"}; do
        kill -TERM -- "-$pid" 2>/dev/null || true
    done
    rm -rf -- "$work"
}
trap finish EXIT
trap 'exit 143' TERM INT HUP

snapshot="$(python3 "$SCRIPT_DIR/lib/build_snapshot.py" current --checkout "$PROJECT_ROOT" "${targets[@]}")"
if [ -z "$snapshot" ]; then
    # One build, so one lock hold, ending in the snapshot the tests below run
    # from. The next build can start while they run.
    TANGENT_SNAPSHOT_FILE="$work/snapshot" \
        "$SCRIPT_DIR/build-chromium.sh" --snapshot "${targets[@]}"
    snapshot="$(cat "$work/snapshot")"
fi
[ -n "$snapshot" ] || { echo "ERROR: the build named no snapshot" >&2; exit 1; }
# scripts/package-release.sh starts the release build now, beside the tests.
[ -z "${TANGENT_GATE_BUILT:-}" ] || touch "$TANGENT_GATE_BUILT"

passed="$snapshot/tangent-snapshot/passed"
mkdir -p "$passed"

run() {
    local name="$1"
    shift
    if [ -f "$passed/$name" ]; then
        echo "PASS: $name, at $(cat "$passed/$name")"
        return
    fi
    echo "== $name, $(date +%H:%M:%S)"
    "$@" || return $?
    date >"$passed/$name"
    echo "PASS: $name, $(date +%H:%M:%S)"
}

# In a process group of its own, so that ending it ends the browsers it started.
lane() {
    local name="$1"
    shift
    set -m
    ( code=0; "$@" >"$work/$name.lane" 2>&1 || code=$?; echo "$code" >"$work/$name.code" ) &
    lanes+=($!)
    set +m
}

sync_lane() {
    run sync "$PROJECT_ROOT/sync/check.sh"
}
# The sync tests of the browser show no window. The others do, one group after the other.
native_lane() {
    run native-sync "$SCRIPT_DIR/test-snapshot.sh" "$snapshot" tangent_sync_unittests
}
window_lane() {
    run routing "$SCRIPT_DIR/test-presentation-contracts.sh" "$snapshot" routing || return $?
    run rare-states "$SCRIPT_DIR/test-presentation-contracts.sh" "$snapshot" rare
}

names=(sync native window)
for name in "${names[@]}"; do lane "$name" "${name}_lane"; done
left=${#names[@]}
while [ "$left" -gt 0 ]; do
    sleep 1
    left=0
    for name in "${names[@]}"; do
        # Each lane's output comes in one piece, when it ends.
        [ ! -f "$work/$name.shown" ] || continue
        [ -s "$work/$name.code" ] || { left=$((left + 1)); continue; }
        touch "$work/$name.shown"
        cat "$work/$name.lane"
        code="$(cat "$work/$name.code")"
        [ "$code" != 0 ] || continue
        echo "ERROR: the $name tests failed ($code). The rest was stopped; what has passed counts next time." >&2
        exit 1
    done
done
echo "PASS: Nightly test gate ($snapshot)"
