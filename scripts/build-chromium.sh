#!/bin/bash
# Build Chromium for Tangent, from this checkout -- the main one or any git
# worktree. Prerequisites: ./scripts/fetch-chromium.sh
#
# Every checkout builds in ONE shared Chromium tree that never moves
# (scripts/lib/chromium_tree.py). Under the machine's build lock, this first
# points that tree at THIS checkout (scripts/point-chromium-tree.py: links,
# stock-file wiring, input mtimes), so switching checkouts recompiles only
# what differs, and the next builder from anywhere gets their own code.
#
# Usage: ./scripts/build-chromium.sh [--dry-run | --snapshot] [target...]
#                                                         (default: chrome)
#   --dry-run   point the tree and regenerate GN, then report how many steps
#               Siso WOULD run (siso -n) without compiling. Skips the Rust
#               build, so a pending Cargo rebuild is not counted.
#   --snapshot  after a successful build, still under the lock, clone the
#               build directory (scripts/lib/build_snapshot.py) and print its
#               path; run tests from it with ./scripts/test-snapshot.sh once
#               this script has exited and released the lock to the next
#               checkout. TANGENT_SNAPSHOT_FILE, if set, receives the path.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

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

# The lock covers the whole build, not only Siso: pointing the tree, Cargo,
# `gn gen` and the presented record must never interleave with another
# checkout's switch or build. A second build fails fast (one per machine).
# shellcheck source=scripts/lib/chromium-tree.sh
source "$SCRIPT_DIR/lib/chromium-tree.sh"
tangent_hold_build_lock "$SCRIPT_DIR/build-chromium.sh" "$@"

tangent_chromium_tree "$PROJECT_ROOT"
if [ ! -d "$CHROMIUM_SRC" ]; then
    echo "ERROR: no Chromium tree at $CHROMIUM_SRC. Run ./scripts/fetch-chromium.sh first" >&2
    echo "       (or set TANGENT_CHROMIUM_DIR to the shared tree's chromium/ directory)." >&2
    exit 1
fi

dry_run=0
snapshot=0
case "${1:-}" in
    --dry-run) dry_run=1; shift ;;
    --snapshot) snapshot=1; shift ;;
esac

# Release packaging selects an isolated output directory through this variable.
# The default is the developer build. Both use this one script, so the
# Rust -> install-name check -> GN snapshot transition exists once.
BUILD_DIR="${TANGENT_BUILD_DIR:-out/Tangent}"
if ! build_dir_error="$(validate_build_dir "$CHROMIUM_SRC" "$BUILD_DIR" 2>&1)"; then
    echo "ERROR: $build_dir_error" >&2
    exit 1
fi
case "${BUILD_DIR#out/}" in
    Tangent-snap-* | .Tangent-snap-*)
        # A snapshot is a frozen copy for tests; building into it would make it
        # stop matching its manifest, and Siso would treat it as a second tree.
        echo "ERROR: $BUILD_DIR is a build snapshot, not a build directory" >&2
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

# Point the shared tree at this checkout before anything reads it: the links,
# the stock patch series, and the
# input mtimes Siso judges staleness by. A no-op when it already serves us.
python3 "$SCRIPT_DIR/point-chromium-tree.py" --checkout "$PROJECT_ROOT"
python3 "$SCRIPT_DIR/point-chromium-tree.py" --status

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
if [ "$building_chrome" -eq 1 ] && [ "$dry_run" -eq 0 ]; then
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

# The PHYSICAL path (tangent_chromium_tree resolves it), so Siso sees one exec
# root whichever checkout, symlink or worktree the build was started from.
cd "$CHROMIUM_SRC"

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

# macOS 14 is Tangent's floor: a WebKit tab's per-profile storage needs
# WKWebsiteDataStore.dataStoreForIdentifier:.
mac_deployment_target = "14.0"
mac_min_system_version = "14.0"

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
# BRANDING.dev is BRANDING with the dev bundle ID (see "Dev identity" below),
# and tangent-dev is the branded asset component, whose macOS icon is the
# blueprint Dev icon.
branding_path_component = "tangent-dev"
branding_file_path = "//chrome/app/theme/tangent/BRANDING.dev"
EOF
    echo "Wrote $BUILD_DIR/args.gn"
fi

# Dev identity. A build that is not a release is its own app to macOS:
# place.tangent.browser.dev, with its own data folder, so a dev build never
# shares permissions, defaults or a default profile with an installed Tangent
# or Tangent Nightly, and never updates itself (tangent_update_policy.cc
# refuses a bundle ID ending in .dev). A release is recognised by
# is_official_build, which scripts/release-args.gn sets and package-release.sh
# writes; this script never gives a release a dev identity.
DEV_BRANDING_PATH="//chrome/app/theme/tangent/BRANDING.dev"
DEV_BRANDING_COMPONENT="tangent-dev"
DEV_PRODUCT_DIRNAME="Tangent Dev"
dev_identity=1
if grep -q '^is_official_build = true' "$BUILD_DIR/args.gn"; then
    dev_identity=0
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

# A dev directory made before the dev identity or the Dev icon still names the
# release branding or the release asset component. Point it at the dev ones,
# once.
if [ "$dev_identity" -eq 1 ]; then
    migrated=0
    if grep -q '^branding_file_path = "//chrome/app/theme/tangent/BRANDING"$' "$BUILD_DIR/args.gn"; then
        sed -i.before-dev-identity \
            's|^branding_file_path = "//chrome/app/theme/tangent/BRANDING"$|branding_file_path = "'"$DEV_BRANDING_PATH"'"|' \
            "$BUILD_DIR/args.gn"
        rm -f "$BUILD_DIR/args.gn.before-dev-identity"
        migrated=1
    fi
    if grep -q '^branding_path_component = "tangent"$' "$BUILD_DIR/args.gn"; then
        sed -i.before-dev-icon \
            's|^branding_path_component = "tangent"$|branding_path_component = "'"$DEV_BRANDING_COMPONENT"'"|' \
            "$BUILD_DIR/args.gn"
        rm -f "$BUILD_DIR/args.gn.before-dev-icon"
        migrated=1
    fi
    if [ "$migrated" -eq 1 ]; then
        echo "Gave existing $BUILD_DIR/args.gn the dev identity and Dev icon"
    fi
fi

gn gen "$BUILD_DIR"

# Leave the machine usable while it builds. Two full builds at once, at full
# priority, exhaust it:
# - at most ONE Chromium build per machine, across every checkout and
#   worktree: the lock taken at the top of this script, which a second build
#   fails fast on instead of piling on;
# - a capped job count (TANGENT_BUILD_JOBS, default 8), which also
#   bounds clang's memory;
# - lowered priority: nice, so the UI and everything interactive win the CPU.
#   The macOS utility QoS clamp is opt-in (TANGENT_BUILD_QOS=utility): it holds
#   each clang near 40% of a core, and with one build per machine nice alone
#   keeps the Mac responsive.
BUILD_JOBS="${TANGENT_BUILD_JOBS:-8}"
BUILD_PRIORITY=(nice -n 10)
if [ "${TANGENT_BUILD_QOS:-}" = "utility" ]; then
    BUILD_PRIORITY+=(taskpolicy -c utility)
fi

if [ "$dry_run" -eq 1 ]; then
    echo "Dry run: counting the steps Siso would run for ${BUILD_TARGETS[*]}..."
    DRY_RUN_LOG="$CHROMIUM_SRC/$BUILD_DIR/tangent-dry-run.log"
    set +e
    "${BUILD_PRIORITY[@]}" \
        autoninja -n -j "$BUILD_JOBS" -C "$BUILD_DIR" "${BUILD_TARGETS[@]}" 2>&1 | tee "$DRY_RUN_LOG"
    dry_status=${PIPESTATUS[0]}
    set -e
    if [ "$dry_status" -ne 0 ]; then
        echo "ERROR: Siso dry run failed; see $DRY_RUN_LOG" >&2
        exit 1
    fi
    # The explain log names why each step is dirty; its head is usually the
    # whole diagnosis when a switch costs more than expected.
    if [ -s "$BUILD_DIR/siso_explain" ]; then
        echo "First reasons Siso gives ($BUILD_DIR/siso_explain):"
        head -n 20 "$BUILD_DIR/siso_explain"
    fi
    exit 0
fi

# What this Siso run sees, so a later switch back to identical content can
# restore these mtimes instead of rebuilding (point-chromium-tree.py, rule a).
python3 "$SCRIPT_DIR/point-chromium-tree.py" --record

echo "Building ${BUILD_TARGETS[*]} with -j $BUILD_JOBS at nice 10 (start: $(date))..."
set +e
"${BUILD_PRIORITY[@]}" \
    autoninja -j "$BUILD_JOBS" -C "$BUILD_DIR" "${BUILD_TARGETS[@]}" 2>&1 | tee "$BUILD_LOG"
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

# The default data folder is not a build setting: Chromium reads it from the
# app's Info.plist (CrProductDirName), which its signer writes for a release.
# A dev build is not signed by it, so the key is written here, after every
# build, because the build writes the file again whenever its inputs change.
# Without the key the folder would be Chromium's own.
if [ "$dev_identity" -eq 1 ]; then
    for dev_plist in "$BUILD_DIR"/*.app/Contents/Info.plist; do
        [ -f "$dev_plist" ] || continue
        case "$dev_plist" in *" Helper"*) continue ;; esac
        if [ "$(plutil -extract CFBundleIdentifier raw "$dev_plist" 2>/dev/null)" \
            != "$(sed -n 's/^MAC_BUNDLE_ID=//p' "$PROJECT_ROOT/tangent-chromium/branding/theme/tangent/BRANDING.dev")" ]; then
            continue
        fi
        plutil -replace CrProductDirName -string "$DEV_PRODUCT_DIRNAME" "$dev_plist"
    done
fi

echo "=== Build complete: $(date) ==="
python3 "$SCRIPT_DIR/point-chromium-tree.py" --status
echo "Build log: $BUILD_LOG"
if [ "$snapshot" -eq 1 ]; then
    SNAPSHOT_PY="$SCRIPT_DIR/lib/build_snapshot.py"
    SNAPSHOT="$(python3 "$SNAPSHOT_PY" create --checkout "$PROJECT_ROOT" \
        --build-dir "$BUILD_DIR" "${BUILD_TARGETS[@]}")"
    echo "Snapshot: $SNAPSHOT"
    if [ -n "${TANGENT_SNAPSHOT_FILE:-}" ]; then
        printf '%s\n' "$SNAPSHOT" > "$TANGENT_SNAPSHOT_FILE"
    fi
    python3 "$SNAPSHOT_PY" gc --checkout "$PROJECT_ROOT" --protect "$SNAPSHOT" || true
    echo "Test it (no lock needed): ./scripts/test-snapshot.sh $(basename "$SNAPSHOT") <binary> [args]"
    echo "Run it: ./scripts/run-tangent.sh --snapshot $(basename "$SNAPSHOT")"
else
    echo "Run: ./scripts/run-tangent.sh"
fi
