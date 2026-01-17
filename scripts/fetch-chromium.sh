#!/bin/bash
# Fetch Chromium source code
# This takes several hours and requires ~30GB disk space initially, ~100GB after build

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
DEPOT_TOOLS="$PROJECT_ROOT/.depot_tools"
CHROMIUM_DIR="$PROJECT_ROOT/chromium"

# Add depot_tools to PATH
export PATH="$DEPOT_TOOLS:$PATH"

echo "=== Tangent: Fetching Chromium Source ==="
echo "Project root: $PROJECT_ROOT"
echo "Chromium will be fetched to: $CHROMIUM_DIR"
echo ""
echo "WARNING: This will download ~30GB and take several hours."
echo "Make sure you have sufficient disk space (~100GB recommended)."
echo ""

# Check if depot_tools is available
if ! command -v gclient &> /dev/null; then
    echo "ERROR: gclient not found. depot_tools may not be set up correctly."
    echo "Expected at: $DEPOT_TOOLS"
    exit 1
fi

# Create chromium directory
mkdir -p "$CHROMIUM_DIR"
cd "$CHROMIUM_DIR"

# Check if already fetched
if [ -d "src" ]; then
    echo "Chromium source already exists at $CHROMIUM_DIR/src"
    echo "To update, run: cd $CHROMIUM_DIR && gclient sync"
    exit 0
fi

echo "Fetching Chromium..."
echo "Start time: $(date)"

# Fetch chromium - this creates .gclient and fetches the source
# Using --no-history to save significant disk space and time
fetch --no-history chromium

echo ""
echo "=== Fetch complete! ==="
echo "End time: $(date)"
echo ""
echo "Chromium source is at: $CHROMIUM_DIR/src"
echo ""
echo "Next steps:"
echo "1. Run ./scripts/build-chromium.sh to build"
echo "2. Study the content embedder API in chromium/src/content/"
