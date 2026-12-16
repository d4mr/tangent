#!/bin/bash
# Synthetic controls only. Never orders a window on screen or opens a store.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/tangent-saved-data.XXXXXX")
trap 'rm -rf "$work"' EXIT
xcrun clang++ -std=c++20 -fobjc-arc -Wall -Wextra -Werror -framework AppKit \
  scripts/saved-data-sheet-test.mm -o "$work/test"
"$work/test" "$@"
