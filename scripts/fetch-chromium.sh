#!/bin/bash
# Fetch Chromium source pinned to a stable release tag (shallow, no history).
# Disk: ~35GB after sync. Time: 1-3 hours depending on connection.
#
# Usage: ./scripts/fetch-chromium.sh [version-tag]
set -euo pipefail

CHROMIUM_VERSION="${1:-150.0.7871.115}"  # Mac stable as of 2026-07-14

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
DEPOT_TOOLS="$PROJECT_ROOT/.depot_tools"
CHROMIUM_DIR="$PROJECT_ROOT/chromium"

export PATH="$DEPOT_TOOLS:$PATH"

echo "=== Tangent: Fetching Chromium $CHROMIUM_VERSION (shallow) ==="

if [ -d "$CHROMIUM_DIR/src/.git" ]; then
    echo "Chromium already exists at $CHROMIUM_DIR/src."
    echo "To re-pin to a different version:"
    echo "  cd chromium/src"
    echo "  git fetch --depth 1 origin refs/tags/NEW_VERSION:refs/tags/NEW_VERSION"
    echo "  git checkout tags/NEW_VERSION"
    echo "  gclient sync -D --no-history"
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
