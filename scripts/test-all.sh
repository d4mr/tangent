#!/bin/bash
# Run Tangent's complete local test pyramid with one build/test process at a
# time. Never invoke this while the app has the GPUI dylib mmapped: rebuilding
# and re-signing that file can SIGBUS the live process.
set -euo pipefail

TANGENT_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
TANGENT_PROJECT_ROOT="$(dirname "$TANGENT_SCRIPT_DIR")"
# shellcheck source=scripts/lib/chromium-tree.sh
source "$TANGENT_SCRIPT_DIR/lib/chromium-tree.sh"
tangent_chromium_tree "$TANGENT_PROJECT_ROOT"
TANGENT_OUT_DIR="$CHROMIUM_SRC/out/Tangent"
TANGENT_DYLIB="$TANGENT_PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"

run_npm() {
    local relative_dir="$1"
    shift
    (
        cd "$TANGENT_PROJECT_ROOT/$relative_dir"
        npm "$@"
    )
}

run_ui_build() {
    "$TANGENT_SCRIPT_DIR/build-ui.sh"
}

run_rust_tests() {
    (
        cd "$TANGENT_PROJECT_ROOT/tangent-ui"
        TANGENT_CARGO_BIN="$(rustup which cargo)"
        TANGENT_RUSTC_BIN="$(rustup which rustc)"
        RUSTC="$TANGENT_RUSTC_BIN" "$TANGENT_CARGO_BIN" test
    )
}

# The agent classifier and scrubber are proven against a vendored copy of
# Chromium's protocol (docs/agent-endpoint.md). A Chromium repin that adds a
# command must fail here until the vendored copy, and so the classification
# test, sees it.
run_cdp_protocol_check() {
    python3 "$TANGENT_PROJECT_ROOT/scripts/vendor-cdp-protocol.py" --check
}

# The agent endpoint's hostile-input parsers. The fuzz crate compiles only
# those modules, never GPUI; nightly is required by cargo-fuzz.
run_agent_fuzz_smoke() {
    (
        cd "$TANGENT_PROJECT_ROOT/tangent-ui"
        local target
        for target in agent_wire agent_scrub agent_endpoint; do
            # The fuzz build needs nightly flags; an inherited RUSTC naming the
            # pinned stable compiler would override +nightly.
            env -u RUSTC cargo +nightly fuzz run "$target" -- -runs=20000 -max_len=8192 \
                || return $?
        done
    )
}

build_chromium_target() {
    "$TANGENT_SCRIPT_DIR/build-chromium.sh" "$1"
}

run_test_binary() {
    local binary="$1"
    shift
    "$binary" "$@"
}

run_signin_surfaces_gate() {
    # --out-dir pins the checker to the directory this pyramid just built;
    # --assume-fresh is honest here and only here, because the `chrome` build
    # completed immediately above. Standalone runs of the checker instead get
    # its bundle-vs-patch staleness check.
    python3 "$TANGENT_PROJECT_ROOT/scripts/check-signin-surfaces-absent.py" \
        --out-dir "$TANGENT_OUT_DIR" \
        --assume-fresh
}

run_full_pyramid() {
    cd "$TANGENT_PROJECT_ROOT"

    # Worker tests are part of the same release and privacy boundary as the
    # native app. A "complete" runner must execute both behavior and type gates.
    run_npm "release/worker" test || return $?
    run_npm "release/worker" run typecheck || return $?
    run_npm "release/crash-worker" test || return $?
    run_npm "release/crash-worker" run typecheck || return $?

    # The ABI suite reads the real release Mach-O and checks freshness against
    # current FFI source. Build it before cargo test so a clean target directory
    # reaches the test pyramid instead of aborting at its first prerequisite.
    run_ui_build || return $?
    run_rust_tests || return $?
    run_cdp_protocol_check || return $?
    run_agent_fuzz_smoke || return $?

    # Build every executable before running it. This prevents stale binaries
    # from turning source regressions or newly-added tests into false greens.
    local target
    for target in \
        chrome \
        unit_tests \
        tangent_browser_tests \
        tangent_workspace_state_fuzzer \
        tangent_gpui_event_router_fuzzer \
        tangent_image_ingest_fuzzer; do
        build_chromium_target "$target" || return $?
    done

    # A build-time source patch removes the Google sign-in and Sync surfaces,
    # so the check reads the built artifact: that proves the code does not ship.
    run_signin_surfaces_gate || return $?

    run_test_binary "$TANGENT_OUT_DIR/unit_tests" \
        --gtest_filter='Workspace*:ExtensionTopology*:*TangentSavedTab*:*Tangent*:ProfileRestoreGate*:SpaceRegistry*:SpaceSelectionRequestReceipt*:Peek*:TabListMutation*:ExtensionProxyMetadataCache*:ExtensionRefusal*' \
        || return $?

    # Six parallel jobs take about half the time of one. Each launcher job has
    # its own temp --user-data-dir.
    run_test_binary "$TANGENT_OUT_DIR/tangent_browser_tests" \
        --gtest_filter='Tangent*' \
        --test-launcher-jobs=6 \
        --tangent-dylib="$TANGENT_DYLIB" \
        || return $?

    for target in \
        tangent_workspace_state_fuzzer \
        tangent_gpui_event_router_fuzzer \
        tangent_image_ingest_fuzzer; do
        run_test_binary "$TANGENT_OUT_DIR/$target" || return $?
    done
}

run_self_test() {
    local -a events=()
    local fail_event=""

    record_event() {
        local event="$1"
        events+=("$event")
        if [ "$event" = "$fail_event" ]; then
            return 97
        fi
    }
    run_npm() {
        local relative_dir="$1"
        shift
        record_event "npm:$relative_dir:$*"
    }
    run_ui_build() {
        record_event "ui-build"
    }
    run_rust_tests() {
        record_event "rust-tests"
    }
    run_cdp_protocol_check() {
        record_event "cdp-protocol-check"
    }
    run_agent_fuzz_smoke() {
        record_event "agent-fuzz-smoke"
    }
    build_chromium_target() {
        record_event "build:$1"
    }
    run_test_binary() {
        record_event "run:${1##*/}"
    }
    run_signin_surfaces_gate() {
        record_event "signin-surfaces-gate"
    }

    run_full_pyramid
    local -a expected=(
        "npm:release/worker:test"
        "npm:release/worker:run typecheck"
        "npm:release/crash-worker:test"
        "npm:release/crash-worker:run typecheck"
        "ui-build"
        "rust-tests"
        "cdp-protocol-check"
        "agent-fuzz-smoke"
        "build:chrome"
        "build:unit_tests"
        "build:tangent_browser_tests"
        "build:tangent_workspace_state_fuzzer"
        "build:tangent_gpui_event_router_fuzzer"
        "build:tangent_image_ingest_fuzzer"
        "signin-surfaces-gate"
        "run:unit_tests"
        "run:tangent_browser_tests"
        "run:tangent_workspace_state_fuzzer"
        "run:tangent_gpui_event_router_fuzzer"
        "run:tangent_image_ingest_fuzzer"
    )
    if [ "${events[*]}" != "${expected[*]}" ]; then
        echo "FAIL: complete-run fixture did not execute the expected pyramid" >&2
        printf 'expected: %s\nactual:   %s\n' \
            "${expected[*]}" "${events[*]}" >&2
        return 1
    fi

    local mutation
    for mutation in \
        "npm:release/crash-worker:test" \
        "cdp-protocol-check" \
        "agent-fuzz-smoke" \
        "signin-surfaces-gate" \
        "run:tangent_gpui_event_router_fuzzer"; do
        events=()
        fail_event="$mutation"
        if run_full_pyramid >/dev/null 2>&1; then
            echo "FAIL: full pyramid ignored failing fixture $mutation" >&2
            return 1
        fi
    done
    echo "PASS: full pyramid includes both Worker suites, the CDP protocol check, the signin-surfaces gate, and all fuzz smokes, and propagates their failures"
}

if [ "${1:-}" = "--self-test" ]; then
    [ "$#" -eq 1 ] || {
        echo "ERROR: --self-test accepts no other arguments" >&2
        exit 2
    }
    run_self_test
    exit $?
fi

# The pyramid builds in the shared tree and then runs what it built. Holding
# the build lock throughout keeps another checkout from re-pointing the tree,
# and rebuilding these binaries, between the build and the run.
tangent_hold_build_lock "$TANGENT_SCRIPT_DIR/test-all.sh" "$@"
run_full_pyramid
echo "PASS: Tangent full test pyramid completed."
