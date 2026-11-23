#!/bin/bash
# Fast, deterministic checks for Tangent-owned code. It starts a
# Chromium build only when --chromium is requested.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
UI_DIR="$PROJECT_ROOT/tangent-ui"

if [ "$#" -gt 1 ] || { [ "$#" -eq 1 ] && [ "$1" != "--chromium" ]; }; then
    echo "Usage: $0 [--chromium]" >&2
    exit 2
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

python3 scripts/check_wiring_complete_test.py
python3 scripts/check-wiring-complete.py
# Every build re-applies the wiring, so a second application must be a no-op.
python3 scripts/apply_wiring_idempotent_test.py
# The edit-site measure a Chromium bump's cost is judged by
# (scripts/wiring-edit-sites.py, docs/chromium-upgrade.md "Re-anchor").
python3 scripts/wiring_edit_sites_test.py
# Every checkout builds in one shared tree; switching it must never leave a
# stale output (point-chromium-tree.py) and must stay cheap.
python3 scripts/point_chromium_tree_test.py
python3 scripts/stage_ui_dylib_test.py
# Tests run from build snapshots outside the lock; who may make, use and delete one.
python3 scripts/build_snapshot_test.py
python3 scripts/check_extension_contract_wiring_test.py
python3 scripts/check-extension-contract-wiring.py
python3 scripts/test_entrypoint_order_test.py
python3 scripts/build_ui_live_dylib_guard_test.py
python3 scripts/check_test_filter_test.py
python3 scripts/reset_tangent_state_test.py
python3 scripts/check_signin_surfaces_absent_test.py
# A WindowServer cursor query per mouse event held DevTools drags at ~2fps.
python3 scripts/check_mouse_path_cursor_query_test.py
python3 scripts/check-mouse-path-cursor-query.py
# A tab's order, activation and lifetime each have one writer.
python3 scripts/check_tab_strip_gateway_test.py
python3 scripts/check-tab-strip-gateway.py

# WebKit is reached by dlopen in the browser process only. This proves the
# scanner can fail; test-all.sh runs it on the built binaries.
"$SCRIPT_DIR/check-webkit-not-linked.sh" --self-test

# An allowlist filter silently omits any suite nobody remembered to add,
# and the omission looks exactly like a passing suite. Checked, not trusted.
python3 scripts/check-test-filter.py

if [ "$#" -eq 1 ]; then
    "$SCRIPT_DIR/build-chromium.sh" chrome
fi

echo "Tangent checks passed."
