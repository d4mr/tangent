#!/bin/bash
# Exercise the AppKit account flow without opening a visible window.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/tangent-account.XXXXXX")
trap 'rm -rf "$work"' EXIT
if [ "$#" -gt 0 ]; then mkdir -p "$1"; fi
xcrun clang++ -std=c++20 -fobjc-arc -Wall -Wextra -Werror -framework AppKit \
  scripts/account-sheet-test.mm -o "$work/account-sheet-test"
"$work/account-sheet-test" "$@"
echo 'PASS: Tangent Account sheet (light, dark, local lab)'
