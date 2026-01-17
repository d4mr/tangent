#!/bin/bash
# Bundle Tangent as a macOS application with proper CEF structure
#
# This creates the required bundle structure for CEF to work:
#   Tangent.app/
#     Contents/
#       Info.plist
#       MacOS/
#         tangent              # Main executable
#       Frameworks/
#         Chromium Embedded Framework.framework/
#         Tangent Helper.app/
#           Contents/
#             Info.plist
#             MacOS/
#               Tangent Helper

set -e

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
BUILD_DIR="$PROJECT_ROOT/build"
APP_NAME="Tangent"
APP_BUNDLE="$BUILD_DIR/$APP_NAME.app"
HELPER_NAME="$APP_NAME Helper"

# Configuration
BUILD_TYPE="${BUILD_TYPE:-debug}"
CARGO_PROFILE="${CARGO_PROFILE:-}"  # Empty for debug, --release for release

if [ "$BUILD_TYPE" = "release" ]; then
    CARGO_PROFILE="--release"
    TARGET_DIR="release"
else
    TARGET_DIR="debug"
fi

echo "Building Tangent ($BUILD_TYPE)..."

# Build the main app and helper
echo "Building tangent-cef-helper..."
(cd "$PROJECT_ROOT/tangent-cef-helper" && cargo build $CARGO_PROFILE)

echo "Building gpui-shell..."
(cd "$PROJECT_ROOT/gpui-shell" && cargo build $CARGO_PROFILE)

# Clean previous bundle
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS"
mkdir -p "$APP_BUNDLE/Contents/Frameworks"
mkdir -p "$APP_BUNDLE/Contents/Resources"

# Create main Info.plist
cat > "$APP_BUNDLE/Contents/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>English</string>
    <key>CFBundleExecutable</key>
    <string>tangent</string>
    <key>CFBundleIdentifier</key>
    <string>com.tangent.browser</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Tangent</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSPrincipalClass</key>
    <string>NSApplication</string>
</dict>
</plist>
PLIST

# Copy main executable
cp "$PROJECT_ROOT/gpui-shell/target/$TARGET_DIR/tangent" "$APP_BUNDLE/Contents/MacOS/"

# Create helper app bundle
HELPER_BUNDLE="$APP_BUNDLE/Contents/Frameworks/$HELPER_NAME.app"
mkdir -p "$HELPER_BUNDLE/Contents/MacOS"

# Create helper Info.plist
cat > "$HELPER_BUNDLE/Contents/Info.plist" << 'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key>
    <string>English</string>
    <key>CFBundleExecutable</key>
    <string>Tangent Helper</string>
    <key>CFBundleIdentifier</key>
    <string>com.tangent.browser.helper</string>
    <key>CFBundleInfoDictionaryVersion</key>
    <string>6.0</string>
    <key>CFBundleName</key>
    <string>Tangent Helper</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>CFBundleVersion</key>
    <string>1</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>LSBackgroundOnly</key>
    <true/>
    <key>LSUIElement</key>
    <true/>
</dict>
</plist>
PLIST

# Copy helper executable (note: macOS expects the name to match CFBundleExecutable)
cp "$PROJECT_ROOT/tangent-cef-helper/target/$TARGET_DIR/tangent-cef-helper" "$HELPER_BUNDLE/Contents/MacOS/$HELPER_NAME"

# Create Frameworks symlink for helper app
# The helper looks for CEF at @executable_path/../Frameworks/...
# So we create a symlink from Helper's Frameworks to the main app's Frameworks
mkdir -p "$HELPER_BUNDLE/Contents/Frameworks"
ln -sf "../../../Chromium Embedded Framework.framework" "$HELPER_BUNDLE/Contents/Frameworks/Chromium Embedded Framework.framework"

# Copy or symlink CEF framework
CEF_FRAMEWORK="$PROJECT_ROOT/cef/current/Release/Chromium Embedded Framework.framework"
if [ -d "$CEF_FRAMEWORK" ]; then
    echo "Copying CEF framework..."
    # Use rsync to copy the framework while preserving symlinks
    rsync -a "$CEF_FRAMEWORK" "$APP_BUNDLE/Contents/Frameworks/"
else
    echo "ERROR: CEF framework not found at $CEF_FRAMEWORK"
    echo "Run scripts/download-cef.sh first"
    exit 1
fi

echo ""
echo "Bundle created at: $APP_BUNDLE"
echo ""
echo "To run:"
echo "  open $APP_BUNDLE"
echo "  # or"
echo "  $APP_BUNDLE/Contents/MacOS/tangent"
echo ""
