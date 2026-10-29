#!/bin/bash
# Render a Tangent chrome surface to PNG, headless, for agents and reviewers
# who cannot look at the running app. docs/render-surface.md has the details.
#
#   ./scripts/render-surface.sh <surface> --out DIR [--state fixture.json]
#       [--theme Midnight,Linen,Pine] [--frames N --dt MS] [--settle MS]
#       [--crop x,y,w,h | --full]
#
# Offscreen Metal windows in its own process: it never touches a running
# Tangent, its profile, or the screen.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
UI="$PROJECT_ROOT/tangent-ui"

# shellcheck source=scripts/lib/xcode-env.sh
source "$SCRIPT_DIR/lib/xcode-env.sh"
tangent_select_xcode >/dev/null

cd "$UI"
CARGO_BIN="$(rustup which cargo)"
export RUSTC
RUSTC="$(rustup which rustc)"

TARGET_DIR="$("$CARGO_BIN" metadata --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')"
BIN="$TARGET_DIR/debug/examples/render_surface"

if [ ! -x "$BIN" ] || [ -n "$(find src examples Cargo.toml Cargo.lock build.rs -newer "$BIN" -print -quit)" ]; then
    nice -n 10 lockf /tmp/tangent-cargo.lock env CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" CARGO_INCREMENTAL=0 \
        "$CARGO_BIN" build --quiet --example render_surface --features render-harness >&2
fi

CLOCK="$TARGET_DIR/debug/librender_surface_clock.dylib"
if [ ! -f "$CLOCK" ] || [ "$UI/examples/render_surface_clock.c" -nt "$CLOCK" ]; then
    xcrun clang -dynamiclib -O2 -o "$CLOCK" "$UI/examples/render_surface_clock.c"
fi

cd "$PROJECT_ROOT"
exec env DYLD_INSERT_LIBRARIES="$CLOCK" "$BIN" "$@"
