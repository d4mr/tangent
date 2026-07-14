#!/bin/bash
# Launch the built browser for development.
#
# Usage:
#   ./scripts/run-tangent.sh            # launch with about:blank
#   ./scripts/run-tangent.sh <url>      # launch with a url
#
# Logs to /tmp/chromium.log (tail -f it in another terminal).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
APP="$PROJECT_ROOT/chromium/src/out/Tangent/Chromium.app/Contents/MacOS/Chromium"
DYLIB="$PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"
OUT_DIR="$PROJECT_ROOT/chromium/src/out/Tangent"

if [ ! -f "$APP" ]; then
    echo "ERROR: Chromium not built yet ($APP missing)" >&2
    exit 1
fi

# Keep the dev dylib reachable next to the binary (the bridge also checks the
# absolute dev path, so this is belt-and-braces).
if [ -f "$DYLIB" ]; then
    # macOS 27 beta dyld rejects the 4-byte-aligned LINKEDIT string pool that
    # current linkers emit; the fixer validates the Mach-O layout, repairs only
    # affected files, and atomically ad-hoc re-signs them.
    python3 "$SCRIPT_DIR/fix-dylib-alignment.py" "$DYLIB"
    ln -sf "$DYLIB" "$OUT_DIR/libtangent_ui.dylib"

    # The window-close SIGBUS (KERN_PROTECTION_FAILURE paging in cold teardown
    # code) faulted in Chromium's OWN component dylibs (libui_views,
    # libui_base_metadata), not libtangent_ui. In a component build every one of
    # them is a file-backed mmap the beta dyld may reject on page-in. Normalize +
    # repair the whole set once per launch (already-aligned files are no-ops).
    shopt -s nullglob
    for lib in "$OUT_DIR"/*.dylib; do
        [ "$lib" = "$OUT_DIR/libtangent_ui.dylib" ] && continue
        # Keep launch output readable; validation errors still go to stderr.
        python3 "$SCRIPT_DIR/fix-dylib-alignment.py" "$lib" >/dev/null
    done
else
    echo "NOTE: libtangent_ui.dylib not built (run ./scripts/build-ui.sh);"
    echo "      browser will run with stock (hidden) chrome UI."
fi

URL="${1:-about:blank}"

# Dev-only synthetic-input harness: the ACTIVE window replays mouse events
# from /tmp/tangent-test-input.txt through the real input path
# (TangentBrowserView::PollTestInput), so the chrome can be exercised and
# verified autonomously.
export TANGENT_TEST_INPUT=1

# Dev dylib override consumed by LoadGpuiBridgeDylib (portable; no hardcoded path).
export TANGENT_DYLIB="$DYLIB"

# Dedicated dev profile: never touch the user's real Chromium profile
# (stock profile also carries a process-singleton lock that collides).
exec "$APP" \
    --user-data-dir="$PROJECT_ROOT/.dev-profile" \
    --remote-debugging-port=9222 \
    --hide-crash-restore-bubble \
    --use-mock-keychain \
    --no-first-run \
    --disable-features=MediaRouter \
    --enable-features=AllowLegacyMV2Extensions \
    --enable-dom-distiller \
    --load-extension="$PROJECT_ROOT/test-extension" \
    --enable-logging=stderr \
    "$URL" 2>/tmp/chromium.log
