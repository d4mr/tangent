#!/bin/bash
# Build Chromium for Tangent
# Prerequisites: Run fetch-chromium.sh first

set -e

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
DEPOT_TOOLS="$PROJECT_ROOT/.depot_tools"
CHROMIUM_SRC="$PROJECT_ROOT/chromium/src"
BUILD_DIR="out/Tangent"

# Add depot_tools to PATH
export PATH="$DEPOT_TOOLS:$PATH"

# Use Xcode (required for Chromium build, not just CommandLineTools)
# This allows the build to work without requiring sudo xcode-select -s
if [ -d "/Applications/Xcode.app/Contents/Developer" ]; then
    export DEVELOPER_DIR="/Applications/Xcode.app/Contents/Developer"
    echo "Using Xcode from: $DEVELOPER_DIR"
fi

echo "=== Tangent: Building Chromium ==="
echo "Chromium source: $CHROMIUM_SRC"
echo "Build directory: $BUILD_DIR"
echo ""

# Check if chromium source exists
if [ ! -d "$CHROMIUM_SRC" ]; then
    echo "ERROR: Chromium source not found at $CHROMIUM_SRC"
    echo "Run ./scripts/fetch-chromium.sh first"
    exit 1
fi

cd "$CHROMIUM_SRC"

# Create build directory if it doesn't exist
if [ ! -d "$BUILD_DIR" ]; then
    echo "Creating build directory with args.gn..."
    mkdir -p "$BUILD_DIR"
    
    # Write args.gn with Tangent-specific build configuration
    cat > "$BUILD_DIR/args.gn" << 'EOF'
# Tangent Chromium Build Configuration
# Optimized for macOS development

# Build type - use debug for development, release for distribution
is_debug = true
is_component_build = true  # Faster incremental builds

# macOS specific
target_os = "mac"
target_cpu = "arm64"  # Change to "x64" for Intel Macs
use_system_xcode = true  # Use system Xcode instead of hermetic

# Enable features we need
enable_nacl = false  # We don't need NaCl
enable_extensions = true  # CRITICAL: Full extension support
enable_plugins = true

# Chrome branding (optional, can help with web compatibility)
# is_chrome_branded = false  # Set true if you have branding license
# google_api_key = ""  # Add API key for Google services

# Reduce build size during development
symbol_level = 1  # Use 2 for full symbols if debugging chromium itself
blink_symbol_level = 0

# Faster builds
use_goma = false  # Set true if you have goma access
use_remoteexec = false

# Content shell for initial development (smaller than full chrome)
# Uncomment to build content_shell instead of full chrome:
# is_official_build = false

# For Tangent integration (will be customized later)
# These options will be adjusted as we develop the content embedder
EOF

    echo "Generated $BUILD_DIR/args.gn"
fi

# Run GN to generate ninja files
echo ""
echo "Running gn gen..."
gn gen "$BUILD_DIR"

# Determine what to build
# For initial development, build content_shell (faster, ~20 min)
# For full browser, build chrome (slower, ~2+ hours)
BUILD_TARGET="${1:-content_shell}"

echo ""
echo "Building $BUILD_TARGET..."
echo "This may take a while (20min-2hrs depending on target and machine)."
echo "Start time: $(date)"
echo ""

# Build using Ninja
# -j flag controls parallelism, autoninja figures out a good default
autoninja -C "$BUILD_DIR" "$BUILD_TARGET"

echo ""
echo "=== Build complete! ==="
echo "End time: $(date)"
echo ""
echo "Built: $CHROMIUM_SRC/$BUILD_DIR/$BUILD_TARGET.app (if building chrome)"
echo "       $CHROMIUM_SRC/$BUILD_DIR/Content Shell.app (if building content_shell)"
echo ""
echo "To run content_shell:"
echo "  $BUILD_DIR/Content\\ Shell.app/Contents/MacOS/Content\\ Shell"
echo ""
echo "To rebuild after changes:"
echo "  cd $CHROMIUM_SRC && autoninja -C $BUILD_DIR $BUILD_TARGET"
