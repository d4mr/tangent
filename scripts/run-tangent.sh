#!/bin/bash
# Launch the built browser for development.
#
# Usage:
#   ./scripts/run-tangent.sh            # restore/open the dev profile normally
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

# A bare Finder/open launch and this dev-profile launch use different Chromium
# process-singleton domains, so macOS can keep both copies of this exact build
# alive. They look nearly identical but have different profiles, flags, and
# Tangent state, so a person can't tell which one a window belongs to. Never
# create that ambiguous state. Multiple windows inside ONE
# running Tangent process still work normally (File > New Window / Cmd+N).
RUNNING_PIDS="$(pgrep -f "^${APP}([[:space:]]|$)" || true)"
if [ -n "$RUNNING_PIDS" ]; then
    echo "ERROR: this Tangent build is already running (PID(s): ${RUNNING_PIDS//$'\n'/, })." >&2
    echo "       Quit every window from that build before launching the dev profile." >&2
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

if [ "$#" -gt 1 ]; then
    echo "Usage: $0 [url]" >&2
    exit 2
fi
# Dev-only synthetic-input harness: the ACTIVE window replays mouse events
# from /tmp/tangent-test-input.txt through the real input path
# (TangentBrowserView::PollTestInput), so the chrome can be exercised and
# verified autonomously. The browser takes --tangent-test-input; this
# script passes it when TANGENT_TEST_INPUT=1 is set. Opt-in (anything with write access to /tmp can inject input while the
# harness is live, so it never defaults on).
TANGENT_TEST_INPUT="${TANGENT_TEST_INPUT-}"
TANGENT_VLOG="${TANGENT_VLOG-}"

# Dedicated dev profile: never touch the user's real Chromium profile
# (stock profile also carries a process-singleton lock that collides).
LAUNCH_ARGS=(
    --user-data-dir="$PROJECT_ROOT/.dev-profile"
    --remote-debugging-port=9222
    --hide-crash-restore-bubble
    --use-mock-keychain
    --no-first-run
    # Never show Chromium's profile picker at startup (it appears once a
    # second profile exists and its window has no Tangent chrome — spec
    # rule 6, docs/cross-profile-spaces.md). Tangent windows always open
    # the Default home profile; SPACES manage which profile content uses.
    --profile-directory=Default
    --disable-features=MediaRouter
    --enable-features=AllowLegacyMV2Extensions
    --enable-dom-distiller
    --load-extension="$PROJECT_ROOT/test-extension"
    --enable-logging=stderr
)
if [ -n "$TANGENT_TEST_INPUT" ]; then
    LAUNCH_ARGS+=(--tangent-test-input)
fi
if [ -n "$TANGENT_VLOG" ]; then
    # Opt-in startup/state traces for diagnosing the workspace cutover without
    # making routine development logs noisy. Chromium's --v flag enables the
    # existing VLOG(1) assertions at the C++/GPUI presentation boundary.
    LAUNCH_ARGS+=(--v=1)
fi
# Dev dylib override consumed by LoadGpuiBridgeDylib (portable; no hardcoded
# path).
if [ -f "$DYLIB" ]; then
    LAUNCH_ARGS+=(--tangent-dylib="$DYLIB")
fi
if [ "$#" -eq 1 ]; then
    LAUNCH_ARGS+=("$1")
fi
exec "$APP" "${LAUNCH_ARGS[@]}" 2>/tmp/chromium.log
