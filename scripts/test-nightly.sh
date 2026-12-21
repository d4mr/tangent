#!/bin/bash
# What a Nightly must pass before scripts/package-release.sh packages it.
#
# A Nightly goes out often, to people who chose to run unreleased builds, and
# is replaced by the next one. So this is the part of scripts/test-all.sh
# that guards their data and where their tabs end up, and that finishes in
# minutes: the sync checks, every native sync test, and the browser tests of
# tab and window routing. Stable still needs all of scripts/test-all.sh.
#
# Like test-all.sh, never run this while the app has the GPUI dylib mmapped.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

"$PROJECT_ROOT/sync/check.sh"

# One build, so one lock hold, ending in the snapshot the tests below run
# from. The next build can start while they run.
record="$(mktemp "${TMPDIR:-/tmp}/tangent-snapshot-path.XXXXXX")"
TANGENT_SNAPSHOT_FILE="$record" "$SCRIPT_DIR/build-chromium.sh" --snapshot \
    chrome tangent_sync_unittests tangent_browser_tests || {
    rm -f "$record"
    exit 1
}
snapshot="$(cat "$record")"
rm -f "$record"
[ -n "$snapshot" ] || { echo "ERROR: the build named no snapshot" >&2; exit 1; }

"$SCRIPT_DIR/test-snapshot.sh" "$snapshot" tangent_sync_unittests
# Also runs the registered rare states offscreen and verifies every result and picture.
"$SCRIPT_DIR/test-presentation-contracts.sh" "$snapshot"
echo "PASS: Nightly test gate ($snapshot)"
