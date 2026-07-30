#!/bin/bash
# Run Tangent's complete local test pyramid with one build/test process at a
# time. Never invoke this while the app has the GPUI dylib mmapped: rebuilding
# and re-signing that file can SIGBUS the live process.
set -euo pipefail

TANGENT_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TANGENT_PROJECT_ROOT="$(dirname "$TANGENT_SCRIPT_DIR")"
TANGENT_OUT_DIR="$TANGENT_PROJECT_ROOT/chromium/src/out/Tangent"
TANGENT_APP="$TANGENT_OUT_DIR/Chromium.app/Contents/MacOS/Chromium"
TANGENT_DYLIB="$TANGENT_PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"

TANGENT_LSOF_BIN="$(command -v lsof || true)"
if [ -z "$TANGENT_LSOF_BIN" ]; then
    echo "ERROR: lsof is required for the live-instance safety gate." >&2
    exit 1
fi

TANGENT_RUNNING_PIDS="$(
    {
        "$TANGENT_LSOF_BIN" -n -t "$TANGENT_APP" 2>/dev/null || true
        "$TANGENT_LSOF_BIN" -n -t "$TANGENT_DYLIB" 2>/dev/null || true
    } | sort -u
)"
if [ -n "$TANGENT_RUNNING_PIDS" ]; then
    echo "ERROR: Tangent is running (PID(s): ${TANGENT_RUNNING_PIDS//$'\n'/, })." >&2
    echo "       Quit it before testing: rebuilding/re-signing its mmapped GPUI dylib can SIGBUS the live process." >&2
    exit 1
fi

cd "$TANGENT_PROJECT_ROOT"

# The ABI suite reads the real release Mach-O and checks freshness against the
# current FFI source. Build it before cargo test so a clean target directory
# reaches the test pyramid instead of aborting at its first prerequisite.
"$TANGENT_SCRIPT_DIR/build-ui.sh"

(
    cd tangent-ui
    TANGENT_CARGO_BIN="$(rustup which cargo)"
    TANGENT_RUSTC_BIN="$(rustup which rustc)"
    RUSTC="$TANGENT_RUSTC_BIN" "$TANGENT_CARGO_BIN" test
)

# BUILD the C++ targets before running them. The chrome gateway may stage the
# already-built release Rust dylib, while this runner keeps its prerequisite
# order explicit for the ABI test above.
#
# This script used to rebuild only the Rust dylib and then execute whatever
# `unit_tests` / `tangent_browser_tests` binaries happened to be sitting in
# out/Tangent. So a C++ production regression -- or a newly added C++ test that
# would fail -- could be introduced, this runner invoked, the STALE binaries
# pass, and line "PASS: Tangent full test pyramid completed" printed. The
# pyramid reported on code it had never compiled.
for target in chrome unit_tests tangent_browser_tests; do
    "$TANGENT_SCRIPT_DIR/build-chromium.sh" "$target"
done

"$TANGENT_OUT_DIR/unit_tests" \
    --gtest_filter='BoostRegistry*:Workspace*:ExtensionTopology*:*TangentSavedTab*:*Tangent*:ProfileRestoreGate*:SpaceRegistry*:SpaceSelectionRequestReceipt*'

# Not higher: per-test time rose from ~6s to ~17s under contention, so the
# return is already flattening and more jobs mostly buys flakiness risk. Raise
# it only with a measurement, not a guess.
"$TANGENT_OUT_DIR/tangent_browser_tests" \
    --gtest_filter='Tangent*' \
    --test-launcher-jobs=6 \
    --tangent-dylib="$TANGENT_DYLIB"

echo "PASS: Tangent full test pyramid completed."
