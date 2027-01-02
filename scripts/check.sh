#!/bin/bash
# Fast, deterministic checks for Tangent-owned code. It starts a
# Chromium build only when --chromium is requested.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
UI_DIR="$PROJECT_ROOT/tangent-ui"

if [ "$#" -gt 1 ]; then
    echo "Usage: $0 [--tools | --chromium]" >&2
    exit 2
fi
case "${1:-}" in
    --tools|--chromium|"") ;;
    *) echo "Usage: $0 [--tools | --chromium]" >&2; exit 2 ;;
esac

cd "$PROJECT_ROOT"
# Independent of each other: each works in a folder of its own.
side_by_side() { python3 scripts/lib/side_by_side.py; }
# The slowest go first, so that none is left running alone at the end.
{
    if [[ "$(uname -s)" == Darwin ]]; then
        echo "scripts/package-release.sh --self-test"
    fi
    # Includes broken menu handoffs and profile-first external links. No Chromium tree needed.
    echo "scripts/check-semantic.sh --fixtures-if-available"
    cat <<'CHECKS'
python3 scripts/point_chromium_tree_test.py
python3 scripts/side_by_side_test.py
python3 scripts/patch_series_test.py
python3 scripts/check_wiring_complete_test.py
python3 scripts/check_test_filter_test.py
python3 scripts/frame_table_test.py
python3 scripts/rare_states.py
python3 scripts/rare_states_test.py
python3 scripts/check_menu_input_test.py
python3 scripts/profile_upgrade_test.py
python3 scripts/check_profile_deletion_test.py
python3 scripts/symbolicate_crash_test.py
python3 scripts/check_keyed_service_factories.py
python3 -I tangent-chromium/packaging/stage_sparkle_test.py
python3 -I tangent-chromium/packaging/stage_bundled_extensions_test.py
python3 scripts/tangent-version.py --self-test
python3 scripts/check-release-manifest.py --self-test
scripts/test-all.sh --self-test
CHECKS
} | side_by_side
if [ "${1:-}" = --tools ]; then
    exit 0
fi

if ! command -v rustup >/dev/null 2>&1; then
    echo "ERROR: rustup is required (https://rustup.rs)." >&2
    exit 1
fi

# abi_drift inspects nm output from the real release dylib and rejects a stale
# artifact. Produce that receipt before cargo test; a debug test build cannot
# prove the exported Mach-O symbol contract.
"$SCRIPT_DIR/build-ui.sh"

cd "$UI_DIR"
CARGO_BIN="$(rustup which cargo)"
RUSTC_BIN="$(rustup which rustc)"
RUSTFMT_BIN="$(rustup which rustfmt)"
export RUSTC="$RUSTC_BIN"

RUST_SOURCES=()
while IFS= read -r -d '' source; do
    RUST_SOURCES+=("$source")
done < <(find src tests -type f -name '*.rs' -print0)

"$RUSTFMT_BIN" --edition 2024 --check "${RUST_SOURCES[@]}"
"$CARGO_BIN" test --locked
"$CARGO_BIN" clippy --locked --all-targets -- -D warnings

cd "$PROJECT_ROOT"
for script in scripts/*.sh scripts/lib/*.sh; do
    bash -n "$script"
done

# `bash -n` is a PARSER. It happily accepts a reference to a variable that is
# never assigned, so under `set -u` the script dies at runtime instead. In a
# build script that can happen after Chromium has compiled. Only these two
# checks are enabled, so this stays a gate for that failure and not a style
# cleanup. Its limit:
# shellcheck assumes an ALL-CAPS unassigned name is an environment variable, so
# SC2154 covers lowercase locals and an all-caps typo is caught only when a
# similar name is assigned nearby (SC2153). check_shellcheck_gate_test.py pins
# both halves and that boundary.
if ! command -v shellcheck >/dev/null 2>&1; then
    echo "ERROR: shellcheck is required (brew install shellcheck)." >&2
    exit 1
fi
shellcheck --include=SC2153,SC2154 scripts/*.sh scripts/lib/*.sh
python3 scripts/check_shellcheck_gate_test.py

git diff --check

{
    # The ignored shared tree must match a pristine replay, including nested DEPS.
    # Tests run from build snapshots outside the lock; who may make, use and delete one.
    # WebKit is reached by dlopen in the browser process only. This proves the
    # scanner can fail; test-all.sh runs it on the built binaries.
    cat <<'CHECKS'
python3 scripts/check-wiring-complete.py
python3 scripts/stage_ui_dylib_test.py
python3 scripts/build_snapshot_test.py
python3 scripts/one_image_test.py
python3 scripts/fast_clock_test.py
python3 scripts/test_nightly_test.py
python3 scripts/test_entrypoint_order_test.py
python3 scripts/build_ui_live_dylib_guard_test.py
python3 scripts/reset_tangent_state_test.py
python3 scripts/run_tangent_test.py
python3 scripts/check_signin_surfaces_absent_test.py
scripts/check-webkit-not-linked.sh --self-test
CHECKS
    if [[ "$(uname -s)" == Darwin ]]; then
        echo "scripts/test-account-sheet.sh"
    fi
} | side_by_side

if [ "$#" -eq 1 ]; then
    "$SCRIPT_DIR/build-chromium.sh" chrome
fi

echo "Tangent checks passed."
