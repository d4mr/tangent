#!/bin/bash
# All browser tests, in the three groups of scripts/test-filters.json. Sourced
# by test-all.sh and test-browser.sh.
#
# A test mostly waits: for an animation, a delay, a page. So most of them run
# on a clock that is faster than the real one (browser/test/fast_clock.mm),
# one or more for each core. TANGENT_TEST_CLOCK=1 TANGENT_TEST_JOBS=6 runs them
# at the speed of a person's browser, which takes five times as long.

# run_browser_groups COMMAND... : COMMAND gets `tangent_browser_tests` and its flags.
run_browser_groups() {
    local group filter clock jobs result=0
    local -a extra=()
    # Launcher and browser switches for every group, split at spaces.
    read -r -a extra <<< "${TANGENT_BROWSER_TEST_ARGS:-}"
    for group in tangent_browser_tests real_time serial; do
        filter="$(python3 "$(dirname "${BASH_SOURCE[0]}")/../check-test-filter.py" --filter "$group")" || return $?
        case "$group" in
            tangent_browser_tests)
                clock="${TANGENT_TEST_CLOCK:-3}"
                jobs="${TANGENT_TEST_JOBS:-$(sysctl -n hw.ncpu)}"
                ;;
            # These ask how long the machine takes, or have a part that only
            # knows real time.
            real_time) clock=1 jobs=4 ;;
            # These ask for a frame rate or are sensitive to load: a few
            # parallel browsers push a held hidden tab below its 55 fps floor.
            serial) clock=1 jobs=1 ;;
        esac
        # Every group runs, so one failure doesn't hide another.
        TANGENT_TEST_CLOCK="$clock" "$@" tangent_browser_tests --gtest_filter="$filter" \
            --test-launcher-jobs="$jobs" ${extra[@]+"${extra[@]}"} || result=$?
    done
    return "$result"
}
