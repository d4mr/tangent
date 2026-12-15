#!/bin/bash
# Ask macOS Launch Services to start the dev bundle. Returns after dispatch.
# The browser stays independent of the invoking shell or editor.
#
# Usage:
#   ./scripts/run-tangent.sh            # restore/open the dev profile normally
#   ./scripts/run-tangent.sh <url>      # launch with a url
#   ./scripts/run-tangent.sh --snapshot SNAPSHOT [url]
#       # launch the app in a build snapshot (build-chromium.sh --snapshot)
#       # with the GPUI dylib cloned into it, so a visual check needs neither
#       # the build lock nor the shared tree to keep serving this checkout
#
# Logs to /tmp/chromium.log (tail -f it in another terminal).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

# shellcheck source=scripts/lib/chromium-tree.sh
source "$SCRIPT_DIR/lib/chromium-tree.sh"
tangent_chromium_tree "$PROJECT_ROOT"
OUT_DIR="$CHROMIUM_SRC/out/Tangent"
DYLIB="$PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"
SNAPSHOT=""
if [ "${1:-}" = "--snapshot" ]; then
    if [ "$#" -lt 2 ]; then
        echo "Usage: $0 --snapshot SNAPSHOT [url]" >&2
        exit 2
    fi
    # Refuses a snapshot another checkout built (scripts/lib/build_snapshot.py).
    SNAPSHOT="$(python3 "$SCRIPT_DIR/lib/build_snapshot.py" resolve \
        --checkout "$PROJECT_ROOT" "$2")"
    OUT_DIR="$SNAPSHOT"
    DYLIB="$(python3 "$SCRIPT_DIR/lib/build_snapshot.py" field "$SNAPSHOT" dylib)"
    shift 2
fi
APP="$OUT_DIR/Tangent.app/Contents/MacOS/Tangent"

if [ ! -f "$APP" ]; then
    echo "ERROR: Chromium not built yet ($APP missing)" >&2
    exit 1
fi

# Every checkout shares one tree and one out/Tangent. The app there is the
# last checkout built; launching it with THIS checkout's dylib would pair one
# checkout's C++ with another's Rust across an ABI nobody built together.
# A snapshot carries its own pairing (its manifest and its cloned dylib).
SERVED="$(readlink "$CHROMIUM_SRC/tangent" || true)"
if [ -z "$SNAPSHOT" ] && [ "$SERVED" != "$PROJECT_ROOT/tangent-chromium" ]; then
    echo "ERROR: the shared Chromium tree serves ${SERVED%/tangent-chromium}, not this checkout." >&2
    echo "       Build from here first: ./scripts/build-chromium.sh chrome" >&2
    echo "       (or launch a snapshot of your own build: --snapshot SNAPSHOT)" >&2
    exit 1
fi

# A bare Finder/open launch and this dev-profile launch use different Chromium
# process-singleton domains, so macOS can keep both copies of this exact build
# alive. They look nearly identical but have different profiles, flags, and
# Tangent state, so a person can't tell which one a window belongs to. Never
# create that ambiguous state. Multiple windows inside ONE
# running Tangent process still work normally (File > New Window / Cmd+N).
# Any build in the shared tree counts -- out/Tangent or a snapshot -- since
# they would contend for the same dev profile's process singleton.
RUNNING_PIDS="$(pgrep -f "^$CHROMIUM_SRC/out/[^/]+/Tangent\.app/Contents/MacOS/Tangent([[:space:]]|$)" || true)"
if [ -n "$RUNNING_PIDS" ]; then
    echo "ERROR: a Tangent build from the shared tree is already running (PID(s): ${RUNNING_PIDS//$'\n'/, })." >&2
    echo "       Quit every window from that build before launching the dev profile." >&2
    exit 1
fi

# The browser loads the dylib named by --tangent-dylib below. Nothing is
# written into $OUT_DIR: out/Tangent/libtangent_ui.dylib is the stage action's
# output in the shared tree, and a symlink there would dirty every next build
# and point the staged copy at one checkout's Cargo output.
#
# tangent-ui/Cargo.toml sets strip = "none" because cargo's strip pass emits
# 4-byte-aligned LINKEDIT string pools, which dyld rejects on macOS 26 and
# later (rust-lang/rust#157750).
if [ ! -f "$DYLIB" ]; then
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
# The profile is overridable so a run can start from CLEAN state without
# destroying the developer's own, which tells a defect from stale state:
# TANGENT_PROFILE_DIR=/tmp/scratch ./scripts/run-tangent.sh
TANGENT_PROFILE_DIR="${TANGENT_PROFILE_DIR-$PROJECT_ROOT/.dev-profile}"

LAUNCH_ARGS=(
    --user-data-dir="$TANGENT_PROFILE_DIR"
    # No --remote-debugging-port: an open CDP port hands every local process the
    # whole browser, cookies included. Agents connect through the paired
    # endpoint (docs/agent-endpoint.md).
    --hide-crash-restore-bubble
    --use-mock-keychain
    # Never show Chromium's profile picker at startup (it appears once a
    # second profile exists and its window has no Tangent chrome — spec
    # rule 6, docs/cross-profile-spaces.md). Tangent windows always open
    # the Default home profile; SPACES manage which profile content uses.
    --profile-directory=Default
    --disable-features=MediaRouter
    --load-extension="$PROJECT_ROOT/test-extension"
    --enable-logging=stderr
)
# Preserve the dev launch default. A fresh profile can opt into first run.
if [ "${TANGENT_FIRST_RUN:-0}" != 1 ]; then
    LAUNCH_ARGS+=(--no-first-run)
fi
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
# The guard above excludes a second shared-tree instance. Target the exact
# bundle (a snapshot may share its bundle ID with another build). Keep the
# URL after --args so it reaches Chromium alongside the dev profile flags.
exec /usr/bin/open -n --stderr /tmp/chromium.log "$OUT_DIR/Tangent.app" \
    --args "${LAUNCH_ARGS[@]}"
