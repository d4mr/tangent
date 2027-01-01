#!/bin/bash
# All browser tests, in the two groups of scripts/test-filters.json. Sourced by
# test-all.sh and test-browser.sh.
#
# They run on a clock that passes faster while a test only waits
# (browser/test/fast_clock.mm), one browser for each core.
# TANGENT_TEST_CLOCK=1 TANGENT_TEST_JOBS=6 runs them at the speed of a person's
# browser, which takes several times as long.

# run_browser_groups COMMAND... : COMMAND gets `tangent_browser_tests` and its flags.
run_browser_groups() {
    local group filter frames jobs result=0
    local -a extra=()
    # Launcher and browser switches for every group, split at spaces.
    read -r -a extra <<< "${TANGENT_BROWSER_TEST_ARGS:-}"
    for group in tangent_browser_tests serial; do
        filter="$(python3 "$(dirname "${BASH_SOURCE[0]}")/../check-test-filter.py" --filter "$group")" || return $?
        case "$group" in
            tangent_browser_tests) frames=3 jobs="${TANGENT_TEST_JOBS:-$(sysctl -n hw.ncpu)}" ;;
            # These ask for a frame rate or are sensitive to load: a few
            # parallel browsers push a held hidden tab below its 55 fps floor.
            # Time is real while they draw.
            # A WebKit tab has a CVDisplayLink, and macOS can crash on that
            # link's own thread while many browsers run, on any clock.
            serial) frames=1 jobs=1 ;;
        esac
        # Every group runs, so one failure doesn't hide another.
        TANGENT_TEST_CLOCK="${TANGENT_TEST_CLOCK:-16}" TANGENT_TEST_CLOCK_FRAMES="$frames" \
            "$@" tangent_browser_tests --gtest_filter="$filter" \
            --test-launcher-jobs="$jobs" ${extra[@]+"${extra[@]}"} || result=$?
    done
    return "$result"
}
