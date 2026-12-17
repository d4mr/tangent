#!/bin/bash
# Exercise the AppKit account flow without opening a visible window.
#
#   scripts/test-account-sheet.sh [PICTURES]   also writes every page as a PNG
#   scripts/test-account-sheet.sh --write      updates what the gallery draws
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/tangent-account.XXXXXX")
trap 'rm -rf "$work"' EXIT
pages=tangent-ui/src/frame/account_pages.json
write=
if [ "${1:-}" = --write ]; then
  write=1
  shift
fi
if [ "$#" -gt 0 ]; then mkdir -p "$1"; fi
xcrun clang++ -std=c++20 -fobjc-arc -Wall -Wextra -Werror -framework AppKit -framework QuartzCore \
  scripts/account-sheet-test.mm -o "$work/account-sheet-test"
# Dates read the same everywhere.
TZ=UTC "$work/account-sheet-test" "$work/pages.json" "$@" \
  -AppleLocale en_US -AppleLanguages '(en)'
if [ -n "$write" ]; then
  cp "$work/pages.json" "$pages"
else
  python3 -I scripts/compare_account_pages.py "$pages" "$work/pages.json"
fi
echo 'PASS: Tangent Account sheet (light, dark, local lab)'
