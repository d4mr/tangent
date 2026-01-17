#!/bin/bash
set -e

# CEF version configuration
CEF_VERSION="143.0.14+gdd46a37+chromium-143.0.7499.193"
CEF_PLATFORM="macosarm64"

# URL encode the + signs
CEF_VERSION_ENCODED=$(echo "$CEF_VERSION" | sed 's/+/%2B/g')

# Distribution type: minimal for development, full for debugging
DIST_TYPE="minimal"

FILENAME="cef_binary_${CEF_VERSION}_${CEF_PLATFORM}_${DIST_TYPE}.tar.bz2"
FILENAME_ENCODED="cef_binary_${CEF_VERSION_ENCODED}_${CEF_PLATFORM}_${DIST_TYPE}.tar.bz2"
URL="https://cef-builds.spotifycdn.com/${FILENAME_ENCODED}"

# Create cef directory
mkdir -p cef
cd cef

# Check if already downloaded
if [ -d "cef_binary_${CEF_VERSION}_${CEF_PLATFORM}_${DIST_TYPE}" ]; then
    echo "CEF already extracted"
    exit 0
fi

# Download if not present
if [ ! -f "$FILENAME" ]; then
    echo "Downloading CEF ${CEF_VERSION}..."
    echo "URL: $URL"
    curl -L -o "$FILENAME" "$URL"
fi

# Extract
echo "Extracting CEF..."
tar -xjf "$FILENAME"

# Create symlink for easier access
ln -sf "cef_binary_${CEF_VERSION}_${CEF_PLATFORM}_${DIST_TYPE}" current

echo "CEF ${CEF_VERSION} ready in cef/current"
echo ""
echo "Contents:"
ls -la current/
