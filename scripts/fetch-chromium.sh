#!/bin/bash
# Fetch Chromium source pinned to a stable release tag (shallow, no history).
# Disk: ~35GB after sync. Time: 1-3 hours depending on connection.
#
# There is ONE tree for every checkout and worktree, at the location
# scripts/lib/chromium_tree.py resolves (the main checkout's chromium/, or
# TANGENT_CHROMIUM_DIR). From a worktree this fetches nothing new if that
# tree exists; it never creates a second one beside the worktree.
#
# Usage: ./scripts/fetch-chromium.sh [version-tag]
set -euo pipefail

CHROMIUM_VERSION="${1:-156.0.8078.74}"  # Mac stable as of 2026-10-28

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

# shellcheck source=scripts/lib/chromium-tree.sh
source "$SCRIPT_DIR/lib/chromium-tree.sh"
tangent_chromium_tree "$PROJECT_ROOT"

export PATH="$DEPOT_TOOLS:$PATH"

echo "=== Tangent: Fetching Chromium $CHROMIUM_VERSION (shallow) ==="

if [ -d "$CHROMIUM_DIR/src/.git" ]; then
    echo "Chromium already exists at $CHROMIUM_DIR/src."
    echo "To re-pin to a different version: ./scripts/repin-chromium.sh NEW_VERSION"
    exit 0
fi

mkdir -p "$CHROMIUM_DIR"
cd "$CHROMIUM_DIR"

# gclient config (managed=False: we control src checkout ourselves)
cat > .gclient << 'EOF'
solutions = [
  {
    "name": "src",
    "url": "https://chromium.googlesource.com/chromium/src.git",
    "managed": False,
    "custom_deps": {},
    "custom_vars": {
      "checkout_pgo_profiles": False,
    },
  },
]
EOF

echo "Cloning src @ $CHROMIUM_VERSION (single shallow snapshot at the tag)..."
echo "Start: $(date)"
git clone --depth 1 --branch "$CHROMIUM_VERSION" \
    https://chromium.googlesource.com/chromium/src.git src

echo "Running gclient sync (deps + toolchain hooks)..."
gclient sync -D --no-history

echo ""
echo "=== Fetch complete: $(date) ==="
echo "Next: ./scripts/build-chromium.sh chrome"
