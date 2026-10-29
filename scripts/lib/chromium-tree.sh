#!/bin/bash
# The one shared Chromium tree, for shell scripts. Source this file.
#
# Every checkout (the main one and each git worktree) builds in the same tree;
# scripts/lib/chromium_tree.py owns where it is and explains why it never
# moves. scripts/point-chromium-tree.py points it at a checkout.

# tangent_chromium_tree CHECKOUT
#
# Sets CHROMIUM_DIR (physical chromium/ path), CHROMIUM_SRC (its src/) and
# DEPOT_TOOLS (the tree's sibling .depot_tools/, which fetch-chromium.sh
# installs next to it). The tree may not exist yet; callers check.
tangent_chromium_tree() {
    local lib_dir
    lib_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
    CHROMIUM_DIR="$(python3 "$lib_dir/chromium_tree.py" "$1")"
    CHROMIUM_SRC="$CHROMIUM_DIR/src"
    DEPOT_TOOLS="$(dirname "$CHROMIUM_DIR")/.depot_tools"
}

# tangent_hold_build_lock SCRIPT [ARGS...]
#
# Re-runs SCRIPT under the machine's one build lock and exits with its status,
# unless this process tree already holds the lock, in which case it returns.
# Everything that changes the shared tree -- pointing it at a checkout,
# re-pinning it, building in it, and running tests out of it -- goes through
# here, so a switch can never land under a running build. A second holder
# fails fast instead of queueing: two parallel builds exhaust the machine.
# TANGENT_BUILD_LOCK selects a different lock for a deliberate second,
# smaller build.
tangent_hold_build_lock() {
    local lock="${TANGENT_BUILD_LOCK:-/tmp/tangent-chromium-build.lock}"
    if [ "${TANGENT_BUILD_LOCK_HELD:-}" = "$lock" ]; then
        return 0
    fi
    local status=0
    TANGENT_BUILD_LOCK_HELD="$lock" lockf -t 0 "$lock" "$@" || status=$?
    if [ "$status" -eq 75 ]; then
        echo "ERROR: another Chromium build or tree switch holds $lock (one per machine)." >&2
        echo "       Wait for it to finish; find it with: pgrep -fl '[l]ockf -t 0 $lock'" >&2
    fi
    exit "$status"
}
