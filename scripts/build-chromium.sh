#!/bin/bash
# Build Chromium for Tangent.
# Prerequisites: ./scripts/fetch-chromium.sh
#
# Usage: ./scripts/build-chromium.sh [target]   (default: chrome)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
DEPOT_TOOLS="$PROJECT_ROOT/.depot_tools"
CHROMIUM_SRC="$PROJECT_ROOT/chromium/src"
# Release packaging selects an isolated output directory through this variable.
# The default is the developer build. Both use this one script, so the
# Rust -> install-name check -> GN snapshot transition exists once.
BUILD_DIR="${TANGENT_BUILD_DIR:-out/Tangent}"
case "$BUILD_DIR" in
    out/*) ;;
    *)
        echo "ERROR: TANGENT_BUILD_DIR must be a relative path below out/" >&2
        exit 1
        ;;
esac
BUILD_TARGETS=("$@")
if [ "${#BUILD_TARGETS[@]}" -eq 0 ]; then
    BUILD_TARGETS=("chrome")
fi
BUILD_LOG="$CHROMIUM_SRC/$BUILD_DIR/tangent-build.log"
UI_DYLIB="$PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"

export PATH="$DEPOT_TOOLS:$PATH"

# shellcheck source=scripts/lib/xcode-env.sh
source "$SCRIPT_DIR/lib/xcode-env.sh"
tangent_select_xcode
tangent_configure_metal_toolchain
echo "Using Xcode at: $DEVELOPER_DIR ($(xcodebuild -version | head -1))"

if [ ! -d "$CHROMIUM_SRC" ]; then
    echo "ERROR: Chromium source not found. Run ./scripts/fetch-chromium.sh first." >&2
    exit 1
fi

# `chrome` is the one gateway that produces a complete runnable bundle. Cargo
# owns the Rust artifact; this script verifies it before GN atomically snapshots
# it into the output tree and copies that snapshot into the framework's
# Versions/<version>/Libraries directory. A standalone Rust build remains
# available for fast dev iteration, but it cannot silently change the dylib
# already captured in an app bundle.
# Multi-target invocations (test-all.sh builds chrome, unit_tests and
# tangent_browser_tests in one pass) must still take this path when chrome is
# among the targets, so match the array rather than a single value.
building_chrome=0
for target in "${BUILD_TARGETS[@]}"; do
    if [ "$target" = "chrome" ]; then
        building_chrome=1
    fi
done
if [ "$building_chrome" -eq 1 ]; then
    TANGENT_APP_PATTERN="$CHROMIUM_SRC/$BUILD_DIR/Chromium.app"
    wait_reported=0
    while pgrep -f "$TANGENT_APP_PATTERN" >/dev/null 2>&1; do
        if [ "$wait_reported" -eq 0 ]; then
            echo "Tangent is running; waiting before rebuilding its mmapped GPUI dylib..."
            wait_reported=1
        fi
        sleep 5
    done

    "$SCRIPT_DIR/build-ui.sh" --release

    EXPECTED_INSTALL_NAME="@loader_path/Libraries/libtangent_ui.dylib"
    ACTUAL_INSTALL_NAME="$(
        otool -D "$UI_DYLIB" | sed -n '2p' | sed 's/^[[:space:]]*//'
    )"
    if [ "$ACTUAL_INSTALL_NAME" != "$EXPECTED_INSTALL_NAME" ]; then
        echo "ERROR: $UI_DYLIB has install name '$ACTUAL_INSTALL_NAME';" >&2
        echo "       expected '$EXPECTED_INSTALL_NAME'." >&2
        exit 1
    fi
fi

cd "$CHROMIUM_SRC"

# Backport narrow upstream fixes needed by newer host toolchains. The script is
# idempotent and becomes a no-op once a future Chromium pin includes them.
python3 "$SCRIPT_DIR/apply-chromium-compat.py" "$CHROMIUM_SRC"

if [ ! -f "$BUILD_DIR/args.gn" ]; then
    mkdir -p "$BUILD_DIR"
    cat > "$BUILD_DIR/args.gn" << 'EOF'
# Tangent dev build: fast compile/link, real-browser features.
is_debug = false
is_component_build = true

# Minimal symbols = fastest compile + link.
symbol_level = 0
blink_symbol_level = 0
v8_symbol_level = 0
dcheck_always_on = false

target_cpu = "arm64"
use_system_xcode = true

# Real-world media support (h264/aac).
proprietary_codecs = true
ffmpeg_branding = "Chrome"

# macOS 27.0 beta SDK workarounds (Xcode 27 beta):
# clang 23-init can't precompile the beta SDK's modulemaps (_Builtin_float error)
use_clang_modules = false
# Beta SDK surfaces new deprecation warnings; don't let -Werror kill the build
treat_warnings_as_errors = false
EOF
    echo "Wrote $BUILD_DIR/args.gn"
fi

gn gen "$BUILD_DIR"

echo "Building ${BUILD_TARGETS[*]} (start: $(date))..."
set +e
autoninja -C "$BUILD_DIR" "${BUILD_TARGETS[@]}" 2>&1 | tee "$BUILD_LOG"
build_status=${PIPESTATUS[0]}
set -e

# Siso has occasionally printed a terminal failure while its wrapper returned
# success. Preserve the real command status and independently reject those
# known failure summaries so automation never reports a false success.
if [ "$build_status" -ne 0 ] || \
    grep -Eq '(^FAILED:|ninja: build stopped|finished with an error|[Bb]uild failed)' "$BUILD_LOG"; then
    echo "ERROR: Chromium build failed; see $BUILD_LOG" >&2
    exit 1
fi

echo "=== Build complete: $(date) ==="
echo "Build log: $BUILD_LOG"
echo "Run: $CHROMIUM_SRC/$BUILD_DIR/Chromium.app/Contents/MacOS/Chromium --use-mock-keychain"
