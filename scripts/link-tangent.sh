#!/bin/bash
# Point the shared Chromium tree at this checkout: link Tangent's C++ and
# branding into it, bring its stock-file wiring to this checkout's, and set
# input mtimes so Siso rebuilds exactly what differs. Takes the machine's
# build lock; scripts/point-chromium-tree.py does the work and explains it.
#
# Chromium's own git repo lives at chromium/src/.git, so our code can't be
# committed there directly: it lives in this repo and is linked in. Every
# checkout and git worktree shares ONE tree (scripts/lib/chromium_tree.py).
#
# ./scripts/build-chromium.sh runs this before every build. Run it by hand
# after ./scripts/fetch-chromium.sh, or to switch without building.
#
# Usage: ./scripts/link-tangent.sh [CHECKOUT]
#   CHECKOUT (default: this one) is pointed at with THIS checkout's link
#   declarations but CHECKOUT's own wiring. It exists to dry-run a worktree
#   whose branch predates the shared tree; a checkout that has this script
#   points itself.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

# shellcheck source=scripts/lib/chromium-tree.sh
source "$SCRIPT_DIR/lib/chromium-tree.sh"
tangent_hold_build_lock "$SCRIPT_DIR/link-tangent.sh" "$@"

exec python3 "$SCRIPT_DIR/point-chromium-tree.py" --checkout "${1:-$PROJECT_ROOT}"
