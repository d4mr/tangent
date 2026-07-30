#!/bin/bash
# Compatibility entry point for developers who used the pre-Chromium/CEF
# bundler. The Chromium target is now the sole runnable-app bundle gateway:
# it builds the pinned Rust chrome, snapshots it into the versioned framework,
# and lets GN assemble the signed macOS bundle.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

echo "bundle-app.sh: delegating to the Chromium app-bundle gateway."
exec "$SCRIPT_DIR/build-chromium.sh" chrome
