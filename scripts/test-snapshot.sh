#!/bin/bash
# Run a test binary from a build snapshot, outside the build lock.
#
# Usage: ./scripts/test-snapshot.sh SNAPSHOT BINARY [ARGS...]
#   SNAPSHOT  a path or name printed by ./scripts/build-chromium.sh --snapshot
#   BINARY    a binary in it, e.g. unit_tests or tangent_browser_tests
#
# The snapshot (scripts/lib/build_snapshot.py) is a copy-on-write clone of the
# shared tree's out/Tangent taken right after this checkout's build, so the
# next checkout can build -- re-pointing the tree and rewriting out/Tangent --
# while these tests run. A snapshot another checkout built is refused: its
# binaries are that checkout's code. Browser tests get the GPUI dylib cloned
# into the snapshot when it was taken, never the checkout's live Cargo output.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
SNAPSHOT_PY="$SCRIPT_DIR/lib/build_snapshot.py"

if [ "$#" -lt 2 ]; then
    echo "Usage: $0 SNAPSHOT BINARY [ARGS...]" >&2
    exit 2
fi
SNAPSHOT="$(python3 "$SNAPSHOT_PY" resolve --checkout "$PROJECT_ROOT" "$1")"
BINARY="$2"
shift 2
case "$BINARY" in
    */* | . | ..)
        echo "ERROR: BINARY is a name inside the snapshot, not a path: $BINARY" >&2
        exit 2
        ;;
esac
if [ ! -x "$SNAPSHOT/$BINARY" ]; then
    echo "ERROR: $SNAPSHOT has no $BINARY. Build it into the snapshot:" >&2
    echo "       ./scripts/build-chromium.sh --snapshot $BINARY" >&2
    exit 1
fi

HEAD_THEN="$(python3 "$SNAPSHOT_PY" field "$SNAPSHOT" head)"
HEAD_NOW="$(git -C "$PROJECT_ROOT" rev-parse HEAD)"
if [ "$HEAD_THEN" != "$HEAD_NOW" ]; then
    echo "NOTE: $SNAPSHOT was built at ${HEAD_THEN:0:9}; this checkout is now at ${HEAD_NOW:0:9}." >&2
fi

ARGS=("$@")
case "$BINARY" in
    *browser_tests)
        DYLIB="$(python3 "$SNAPSHOT_PY" field "$SNAPSHOT" dylib)"
        if [ -z "$DYLIB" ]; then
            echo "ERROR: $SNAPSHOT holds no GPUI dylib (the checkout had none built)." >&2
            exit 1
        fi
        ARGS=("--tangent-dylib=$DYLIB" ${ARGS[@]+"${ARGS[@]}"})
        ;;
esac

# Disk the snapshots hold grows as the live tree diverges from them; drop
# expired ones first.
python3 "$SNAPSHOT_PY" gc --checkout "$PROJECT_ROOT" --protect "$SNAPSHOT" || true

echo "Running $BINARY from $SNAPSHOT"
exec "$SNAPSHOT/$BINARY" ${ARGS[@]+"${ARGS[@]}"}
