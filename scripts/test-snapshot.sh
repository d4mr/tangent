#!/bin/bash
# Run a test binary from a build snapshot, outside the build lock.
#
# Usage: ./scripts/test-snapshot.sh SNAPSHOT BINARY [ARGS...]
#   SNAPSHOT  a path or name printed by ./scripts/build-chromium.sh --snapshot
#   BINARY    a binary in it, e.g. unit_tests or tangent_browser_tests
# Browser windows use normal placement by default. Set TANGENT_TEST_DISPLAY
# to desktop or offscreen for one run, or set tangent.testDisplay in local Git
# config for this clone. Only offscreen mode requires Secant's display helper.
# TANGENT_TEST_CLOCK=2 to 16 lets time pass that many times as fast while a test
# in tangent_browser_tests only waits (browser/test/fast_clock.mm), and
# TANGENT_TEST_CLOCK_FRAMES (3) that many times while it draws. The time limits
# below are read from that clock, so they grow with it.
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

usage() {
    echo "Usage: $0 SNAPSHOT BINARY [ARGS...]"
    echo "For browser tests, TANGENT_TEST_DISPLAY=desktop|offscreen overrides the local"
    echo "Git setting tangent.testDisplay. New clones use desktop."
}
if [ "${1:-}" = "--help" ]; then
    usage
    exit 0
fi
if [ "$#" -lt 2 ]; then
    usage >&2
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
        display_mode="${TANGENT_TEST_DISPLAY:-$(git -C "$PROJECT_ROOT" config --local --default desktop --get tangent.testDisplay)}"
        case "$display_mode" in
            desktop)
                # A display ID inherited from another tool must not enable the
                # test-only AppKit hooks on a normal run.
                unset SECANT_OFFSCREEN_DISPLAY
                ;;
            offscreen)
                SECANT_OFFSCREEN_DISPLAY="$(python3 "$SCRIPT_DIR/lib/offscreen_display.py" "$SNAPSHOT/$BINARY")"
                export SECANT_OFFSCREEN_DISPLAY
                echo "Running browser tests on Secant Offscreen ($SECANT_OFFSCREEN_DISPLAY)"
                ;;
            *)
                echo "Unknown test display '$display_mode'. Choose desktop or offscreen." >&2
                exit 2
                ;;
        esac
        clock="${TANGENT_TEST_CLOCK:-1}"
        case "$clock" in
            1) ;;
            [2-9] | 1[0-6]) echo "Waiting up to $clock times as fast as real time" ;;
            *)
                echo "Unknown TANGENT_TEST_CLOCK '$clock'. Choose a whole number from 1 to 16." >&2
                exit 2
                ;;
        esac
        # Six browsers at once on a busy Mac need more than Chromium's 30
        # seconds for the slowest steps, like uBlock reading its filter lists.
        # Only a wait that fails takes this long. A test reads these limits from
        # its own clock. The launcher waits in real time for a test that hangs,
        # and compares the length a test reports: room for one failed wait, but
        # no more than minutes.
        wait=$((clock < 4 ? clock * 90000 : 360000))
        whole=$((wait + 60000 > 240000 ? wait + 60000 : 240000))
        # Chromium's test launcher turns on a list of field trials that no
        # one who runs Tangent has. They can hide a crash that people would
        # see. A later argument wins.
        ARGS=("--tangent-dylib=$DYLIB" "--disable-field-trial-config"
              "--ui-test-action-timeout=$((clock * 10000))"
              "--ui-test-action-max-timeout=$wait" "--test-launcher-timeout=$whole"
              ${ARGS[@]+"${ARGS[@]}"})
        ;;
esac

# Disk the snapshots hold grows as the live tree diverges from them; drop
# expired ones first.
python3 "$SNAPSHOT_PY" gc --checkout "$PROJECT_ROOT" --protect "$SNAPSHOT" || true

echo "Running $BINARY from $SNAPSHOT"
exec "$SNAPSHOT/$BINARY" ${ARGS[@]+"${ARGS[@]}"}
