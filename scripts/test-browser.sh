#!/bin/bash
# Run the browser suite, or an explicit filter, from a checkout-owned snapshot.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd -P)"
snapshot="${1:?Usage: test-browser.sh SNAPSHOT [gtest and launcher flags]}"
shift
if [ "$#" -eq 0 ]; then
    set -- '--gtest_filter=Tangent*' --test-launcher-jobs=1
fi
exec "$here/test-snapshot.sh" "$snapshot" tangent_browser_tests "$@"
