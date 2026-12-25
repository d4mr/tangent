#!/bin/bash
# Run Tangent's complete local test pyramid. Never invoke this while the app
# has the GPUI dylib mmapped: rebuilding and re-signing that file can SIGBUS
# the live process.
#
# The machine's build lock is held only while Chromium builds: the build ends
# in a snapshot of its output (build-chromium.sh --snapshot), and every
# Chromium test below runs from that snapshot, so the next checkout can build
# in the shared tree meanwhile.
set -euo pipefail

TANGENT_SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
TANGENT_PROJECT_ROOT="$(dirname "$TANGENT_SCRIPT_DIR")"
# Set by build_chromium_snapshot: the snapshot this run's Chromium tests use.
TANGENT_SNAPSHOT=""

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
run_semantic_checks() {
    "$TANGENT_SCRIPT_DIR/check-semantic.sh" "$TANGENT_SNAPSHOT"
}

run_cdp_protocol_check() {
    python3 "$TANGENT_PROJECT_ROOT/scripts/vendor-cdp-protocol.py" --check
}

# The same test selection drives both execution and binary registration checks.
test_filter() {
    python3 "$TANGENT_SCRIPT_DIR/check-test-filter.py" --filter "$1"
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

# One build of every target, so one lock hold, ending in one snapshot that
# holds all of them together.
build_chromium_snapshot() {
    local record
    record="$(mktemp "${TMPDIR:-/tmp}/tangent-snapshot-path.XXXXXX")"
    TANGENT_SNAPSHOT_FILE="$record" \
        "$TANGENT_SCRIPT_DIR/build-chromium.sh" --snapshot "$@" || {
        rm -f "$record"
        return 1
    }
    TANGENT_SNAPSHOT="$(cat "$record")"
    rm -f "$record"
    [ -n "$TANGENT_SNAPSHOT" ]
}

# test-snapshot.sh refuses a snapshot this checkout did not build and gives
# browser tests the GPUI dylib cloned into the snapshot.
run_test_binary() {
    "$TANGENT_SCRIPT_DIR/test-snapshot.sh" "$TANGENT_SNAPSHOT" "$@"
}

run_signin_surfaces_gate() {
    # --out-dir pins the checker to the snapshot this pyramid just built;
    # --assume-fresh is honest here and only here, because the snapshot is
    # exactly the `chrome` build completed immediately above. Standalone runs
    # of the checker instead get its bundle-vs-patch staleness check.
    python3 "$TANGENT_PROJECT_ROOT/scripts/check-signin-surfaces-absent.py" \
        --out-dir "$TANGENT_SNAPSHOT" \
        --assume-fresh
}

run_webkit_link_gate() {
    # A WebKit load command would put WebKit inside every sandboxed helper.
    "$TANGENT_PROJECT_ROOT/scripts/check-webkit-not-linked.sh" "$TANGENT_SNAPSHOT"
}

run_profile_upgrade() {
    python3 "$TANGENT_SCRIPT_DIR/profile_upgrade.py" "$TANGENT_UPGRADE_FROM" "$TANGENT_SNAPSHOT"
}

run_sync_checks() {
    "$TANGENT_PROJECT_ROOT/sync/check.sh"
}

run_full_pyramid() {
    cd "$TANGENT_PROJECT_ROOT"

    # Worker tests are part of the same release and privacy boundary as the
    # native app. A "complete" runner must execute both behavior and type gates.
    run_npm "release/worker" test || return $?
    run_npm "release/worker" run typecheck || return $?
    run_npm "release/crash-worker" test || return $?
    run_npm "release/crash-worker" run typecheck || return $?
    run_npm "release/safe-worker" test || return $?
    run_npm "release/safe-worker" run typecheck || return $?
    run_sync_checks || return $?

    # The ABI suite reads the real release Mach-O and checks freshness against
    # current FFI source. Build it before cargo test so a clean target directory
    # reaches the test pyramid instead of aborting at its first prerequisite.
    run_ui_build || return $?
    run_rust_tests || return $?
    run_cdp_protocol_check || return $?
    run_agent_fuzz_smoke || return $?

    # Build every executable before running it. This prevents stale binaries
    # from turning source regressions or newly-added tests into false greens.
    build_chromium_snapshot \
        chrome \
        tangent_unittests \
        tangent_update_unittests \
        tangent_sync_unittests \
        tangent_browser_tests \
        tangent_workspace_state_fuzzer \
        tangent_gpui_event_router_fuzzer \
        tangent_image_ingest_fuzzer || return $?

    # Release jobs can supply a retained baseline. Never substitute the new
    # binary if the baseline is absent or does not contain the seed tests.
    if [ "${TANGENT_UPGRADE_FROM+x}" = x ]; then
        if [ -z "$TANGENT_UPGRADE_FROM" ]; then
            echo "TANGENT_UPGRADE_FROM must name the baseline snapshot" >&2
            return 1
        fi
        run_profile_upgrade || return $?
    fi

    # A build-time source patch removes the Google sign-in and Sync surfaces,
    # so the check reads the built artifact: that proves the code does not ship.
    run_signin_surfaces_gate || return $?
    run_webkit_link_gate || return $?

    run_test_binary tangent_sync_unittests || return $?
    run_semantic_checks || return $?

    local parallel_filter serial_filter
    parallel_filter="$(test_filter tangent_browser_tests)" || return $?
    serial_filter="$(test_filter serial)" || return $?
    run_test_binary tangent_unittests || return $?
    run_test_binary tangent_update_unittests || return $?

    # Six parallel jobs take about half the time of one. Each launcher job has
    # its own temp --user-data-dir.
    # TANGENT_BROWSER_TEST_ARGS (word-split, optional) adds launcher/browser
    # switches. TANGENT_TEST_DISPLAY is handled by test-snapshot.sh.
    local -a browser_test_args=()
    read -r -a browser_test_args <<< "${TANGENT_BROWSER_TEST_ARGS:-}"
    run_test_binary tangent_browser_tests \
        --gtest_filter="$parallel_filter" \
        --test-launcher-jobs=6 \
        ${browser_test_args[@]+"${browser_test_args[@]}"} \
        || return $?
    # Tests that assert a frame rate measure the machine as much as the code:
    # six parallel browsers push a held hidden tab below its 55 fps floor. They
    # run one at a time after the parallel batch, and so do the load-sensitive
    # tests listed above.
    run_test_binary tangent_browser_tests \
        --gtest_filter="$serial_filter" \
        --test-launcher-jobs=1 \
        ${browser_test_args[@]+"${browser_test_args[@]}"} \
        || return $?

    local target
    for target in \
        tangent_workspace_state_fuzzer \
        tangent_gpui_event_router_fuzzer \
        tangent_image_ingest_fuzzer; do
        run_test_binary "$target" || return $?
    done
}

run_self_test() {
    local -a events=()
    local fail_event=""
    local TANGENT_UPGRADE_FROM="fixture-baseline"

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
    run_sync_checks() {
        record_event "sync-checks"
    }
    run_ui_build() {
        record_event "ui-build"
    }
    run_rust_tests() {
        record_event "rust-tests"
    }
    run_semantic_checks() {
        record_event "semantic-checks"
    }
    run_cdp_protocol_check() {
        record_event "cdp-protocol-check"
    }
    run_agent_fuzz_smoke() {
        record_event "agent-fuzz-smoke"
    }
    build_chromium_snapshot() {
        record_event "build-snapshot:$*"
    }
    run_profile_upgrade() {
        record_event "profile-upgrade"
    }
    run_test_binary() {
        local binary="$1" arg serial=""
        shift
        if [ "$binary" = tangent_sync_unittests ] && [ "$#" -ne 0 ]; then
            echo "FAIL: run every sync test" >&2
            return 1
        fi
        for arg in "$@"; do
            [ "$arg" = "--test-launcher-jobs=1" ] && serial=":serial"
        done
        record_event "run:$binary$serial"
    }
    run_signin_surfaces_gate() {
        record_event "signin-surfaces-gate"
    }
    run_webkit_link_gate() {
        record_event "webkit-link-gate"
    }

    run_full_pyramid
    local -a expected=(
        "npm:release/worker:test"
        "npm:release/worker:run typecheck"
        "npm:release/crash-worker:test"
        "npm:release/crash-worker:run typecheck"
        "npm:release/safe-worker:test"
        "npm:release/safe-worker:run typecheck"
        "sync-checks"
        "ui-build"
        "rust-tests"
        "cdp-protocol-check"
        "agent-fuzz-smoke"
        "build-snapshot:chrome tangent_unittests tangent_update_unittests tangent_sync_unittests tangent_browser_tests tangent_workspace_state_fuzzer tangent_gpui_event_router_fuzzer tangent_image_ingest_fuzzer"
        "profile-upgrade"
        "signin-surfaces-gate"
        "webkit-link-gate"
        "run:tangent_sync_unittests"
        "semantic-checks"
        "run:tangent_unittests"
        "run:tangent_update_unittests"
        "run:tangent_browser_tests"
        "run:tangent_browser_tests:serial"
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
        "sync-checks" \
        "npm:release/worker:test" \
        "npm:release/crash-worker:test" \
        "npm:release/safe-worker:test" \
        "cdp-protocol-check" \
        "agent-fuzz-smoke" \
        "profile-upgrade" \
        "signin-surfaces-gate" \
        "webkit-link-gate" \
        "build-snapshot:chrome tangent_unittests tangent_update_unittests tangent_sync_unittests tangent_browser_tests tangent_workspace_state_fuzzer tangent_gpui_event_router_fuzzer tangent_image_ingest_fuzzer" \
        "semantic-checks" \
        "run:tangent_browser_tests:serial" \
        "run:tangent_gpui_event_router_fuzzer"; do
        events=()
        fail_event="$mutation"
        if run_full_pyramid >/dev/null 2>&1; then
            echo "FAIL: full pyramid ignored failing fixture $mutation" >&2
            return 1
        fi
    done
    fail_event=""
    TANGENT_UPGRADE_FROM=""
    if run_full_pyramid >/dev/null 2>&1; then
        echo "FAIL: accepted an empty upgrade baseline" >&2
        return 1
    fi
    unset TANGENT_UPGRADE_FROM
    events=()
    run_full_pyramid || return $?
    if [[ " ${events[*]} " == *" profile-upgrade "* ]]; then
        echo "FAIL: tried a cross-build upgrade without a baseline" >&2
        return 1
    fi
    echo "PASS: full pyramid propagates failures and runs the profile upgrade when a baseline is supplied"
}

if [ "${1:-}" = "--self-test" ]; then
    [ "$#" -eq 1 ] || {
        echo "ERROR: --self-test accepts no other arguments" >&2
        exit 2
    }
    run_self_test
    exit $?
fi

# No build lock here: build-chromium.sh takes it for the build alone, and the
# tests run from the snapshot that build left, which no later build touches.
if [ "$#" -ne 0 ]; then
    echo "Usage: $0 [--self-test]" >&2
    exit 2
fi
run_full_pyramid
echo "PASS: Tangent full test pyramid completed."
