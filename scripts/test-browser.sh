#!/bin/bash
# Run all browser tests, or those of an explicit filter, from a checkout-owned
# snapshot. Without flags the tests run in the groups of lib/browser-groups.sh.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd -P)"
snapshot="${1:?Usage: test-browser.sh SNAPSHOT [gtest and launcher flags]}"
shift
if [ "$#" -eq 0 ]; then
    # shellcheck source=scripts/lib/browser-groups.sh
    source "$here/lib/browser-groups.sh"
    run_browser_groups "$here/test-snapshot.sh" "$snapshot"
    exit
fi
exec "$here/test-snapshot.sh" "$snapshot" tangent_browser_tests "$@"
