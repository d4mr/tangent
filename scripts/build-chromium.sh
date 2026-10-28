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

validate_build_dir() {
    python3 - "$1" "$2" <<'PY'
import os
import sys

source, raw = sys.argv[1:]
if os.path.isabs(raw) or not raw.startswith("out/"):
    sys.exit("TANGENT_BUILD_DIR must be a relative path below out/")
if os.path.normpath(raw) != raw:
    sys.exit("TANGENT_BUILD_DIR must not contain '.', '..', or empty components")

source = os.path.realpath(source)
out = os.path.realpath(os.path.join(source, "out"))
target = os.path.realpath(os.path.join(source, raw))
try:
    out_below_source = os.path.commonpath([source, out]) == source
    target_below_out = os.path.commonpath([out, target]) == out
except ValueError:
    out_below_source = False
    target_below_out = False
if not out_below_source or not target_below_out or target == out:
    sys.exit("TANGENT_BUILD_DIR must resolve below chromium/src/out")
PY
}

run_build_dir_self_test() {
    local test_root
    test_root="$(mktemp -d "${TMPDIR:-/tmp}/tangent-build-dir.XXXXXX")"
    local source="$test_root/chromium/src"
    local outside="$test_root/outside"
    mkdir -p "$source/out" "$outside"
    ln -s "$outside" "$source/out/link"

    validate_build_dir "$source" "out/Tangent"
    local candidate
    for candidate in \
        "out/../../../../escape" \
        "out/Tangent/../escape" \
        "out//Tangent" \
        "/tmp/escape" \
        "out/link/escape"; do
        if validate_build_dir "$source" "$candidate" 2>/dev/null; then
            echo "FAIL: build-dir gate accepted $candidate" >&2
            return 1
        fi
    done

    unlink "$source/out/link"
    rmdir "$source/out" "$source" "$test_root/chromium" "$outside" "$test_root"
    echo "PASS: build-dir gate accepts a contained output and rejects traversal, non-canonical, absolute, and symlink escapes"
}

if [ "${1:-}" = "--self-test" ]; then
    [ "$#" -eq 1 ] || {
        echo "ERROR: --self-test accepts no other arguments" >&2
        exit 2
    }
    run_build_dir_self_test
    exit $?
fi

# Release packaging selects an isolated output directory through this variable.
# The default is the developer build. Both use this one script, so the
# Rust -> install-name check -> GN snapshot transition exists once.
BUILD_DIR="${TANGENT_BUILD_DIR:-out/Tangent}"
if ! build_dir_error="$(validate_build_dir "$CHROMIUM_SRC" "$BUILD_DIR" 2>&1)"; then
    echo "ERROR: $build_dir_error" >&2
    exit 1
fi
BUILD_TARGETS=("$@")
if [ "${#BUILD_TARGETS[@]}" -eq 0 ]; then
    BUILD_TARGETS=("chrome")
fi
BUILD_LOG="$CHROMIUM_SRC/$BUILD_DIR/tangent-build.log"
UI_DYLIB="$PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"

export PATH="$DEPOT_TOOLS:$PATH"

# Since Chromium 156, Dawn's Tint generate_sources action runs Dawn's own
# CIPD-pinned Go (third_party/dawn/tools/golang). An exported GOROOT, such as
# a version manager's shell activation, points that binary at a different
# standard library and fails the step ("compile: version ... does not match go
# tool version ..."). The build owns its Go toolchain; never inherit one.
unset GOROOT GOTOOLCHAIN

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
    TANGENT_APP_PATTERN="$CHROMIUM_SRC/$BUILD_DIR/Tangent.app"
    # Announce the wait repeatedly, with the PIDs and how long it has been
    # waiting. A silent wait looks the same as a hung build.
    waited=0
    while pgrep -f "$TANGENT_APP_PATTERN" >/dev/null 2>&1; do
        if [ $((waited % 15)) -eq 0 ]; then
            running_pids="$(pgrep -f "$TANGENT_APP_PATTERN" | tr '\n' ' ')"
            echo "Waiting ${waited}s for Tangent to quit before rebuilding its" \
                 "mmapped GPUI dylib (PID(s): ${running_pids%% }). Quit it to continue." >&2
        fi
        sleep 5
        waited=$((waited + 5))
    done
    if [ "$waited" -gt 0 ]; then
        echo "Tangent exited after ${waited}s; continuing." >&2
    fi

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

# Tangent branding. The dev build carries it too, so the app that runs every
# day is the product.
# The company/copyright strings in BRANDING remain TODO-DECIDE; those only
# affect metadata, and PRODUCT_FULLNAME is what names the bundle.
branding_path_component = "tangent"
branding_file_path = "//chrome/app/theme/tangent/BRANDING"
EOF
    echo "Wrote $BUILD_DIR/args.gn"
fi

# args.gn is only written when ABSENT, so an existing checkout would keep
# building Chromium.app forever. Ensure the branding args are present on every
# run instead of only at creation.
if ! grep -q '^branding_path_component' "$BUILD_DIR/args.gn"; then
    cat >> "$BUILD_DIR/args.gn" << 'EOF'

branding_path_component = "tangent"
branding_file_path = "//chrome/app/theme/tangent/BRANDING"
EOF
    echo "Added Tangent branding to existing $BUILD_DIR/args.gn"
fi

gn gen "$BUILD_DIR"

# Leave the machine usable while it builds. Two full builds at once, at full
# priority, exhaust it:
# - at most ONE Chromium build per machine, across every checkout and
#   worktree: a second one fails fast instead of piling on (a person may
#   deliberately run a second, smaller one with its own TANGENT_BUILD_LOCK);
# - a capped job count (TANGENT_BUILD_JOBS, default 8), which also
#   bounds clang's memory;
# - lowered priority: nice plus the macOS utility QoS clamp, so the UI and
#   everything interactive always win the CPU.
BUILD_LOCK="${TANGENT_BUILD_LOCK:-/tmp/tangent-chromium-build.lock}"
BUILD_JOBS="${TANGENT_BUILD_JOBS:-8}"
echo "Building ${BUILD_TARGETS[*]} with -j $BUILD_JOBS at low priority (start: $(date))..."
set +e
lockf -t 0 "$BUILD_LOCK" \
    nice -n 10 taskpolicy -c utility \
    autoninja -j "$BUILD_JOBS" -C "$BUILD_DIR" "${BUILD_TARGETS[@]}" 2>&1 | tee "$BUILD_LOG"
build_status=${PIPESTATUS[0]}
set -e
if [ "$build_status" -eq 75 ]; then
    echo "ERROR: another Chromium build holds $BUILD_LOCK (one per machine)." >&2
    echo "Wait for it to finish; find it with: pgrep -fl '[s]iso ninja'" >&2
    exit 1
fi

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
echo "Run: ./scripts/run-tangent.sh"
