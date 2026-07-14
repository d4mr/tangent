#!/bin/bash
# Locate a full Xcode installation without changing the user's global
# xcode-select setting. Source this file and call tangent_select_xcode.

tangent_select_xcode() {
    local candidates=()
    local candidate developer_dir

    # TANGENT_XCODE may point at either Xcode.app or Contents/Developer.
    if [ -n "${TANGENT_XCODE:-}" ]; then
        candidate="$TANGENT_XCODE"
        if [[ "$candidate" == *.app ]]; then
            developer_dir="$candidate/Contents/Developer"
        else
            developer_dir="$candidate"
        fi
        if ! DEVELOPER_DIR="$developer_dir" xcodebuild -version >/dev/null 2>&1; then
            echo "ERROR: TANGENT_XCODE is not a working full Xcode: $TANGENT_XCODE" >&2
            return 1
        fi
        export DEVELOPER_DIR="$developer_dir"
        export SDKROOT
        SDKROOT="$(DEVELOPER_DIR="$developer_dir" xcrun --sdk macosx --show-sdk-path)"
        return 0
    fi
    if [ -n "${DEVELOPER_DIR:-}" ]; then
        candidates+=("$DEVELOPER_DIR")
    fi

    candidate="$(xcode-select -p 2>/dev/null || true)"
    if [ -n "$candidate" ]; then
        candidates+=("$candidate")
    fi

    # Prefer stable Xcode when neither the environment nor xcode-select chose
    # one. The beta remains a supported fallback.
    candidates+=(
        "/Applications/Xcode.app"
        "/Applications/Xcode-beta.app"
    )

    for candidate in "${candidates[@]}"; do
        if [[ "$candidate" == *.app ]]; then
            developer_dir="$candidate/Contents/Developer"
        else
            developer_dir="$candidate"
        fi

        if DEVELOPER_DIR="$developer_dir" xcodebuild -version >/dev/null 2>&1; then
            export DEVELOPER_DIR="$developer_dir"
            export SDKROOT
            SDKROOT="$(DEVELOPER_DIR="$developer_dir" xcrun --sdk macosx --show-sdk-path)"
            return 0
        fi
    done

    echo "ERROR: no working full Xcode installation found." >&2
    echo "Install Xcode, select it with xcode-select, or set TANGENT_XCODE" >&2
    echo "to an Xcode.app (or its Contents/Developer directory)." >&2
    return 1
}

tangent_configure_metal_toolchain() {
    local component_json search_path metal_bin helper_dir

    # When Xcode has an external Metal component, always route Metal actions to
    # it explicitly. Some beta builds resolve it in the parent shell but lose
    # it inside Siso's sanitized action environment.
    if ! component_json="$(
        DEVELOPER_DIR="$DEVELOPER_DIR" \
            xcodebuild -showComponent MetalToolchain -json 2>/dev/null
    )"; then
        # Older Xcode versions bundle Metal and need no routing shim.
        if DEVELOPER_DIR="$DEVELOPER_DIR" xcrun metal --version >/dev/null 2>&1; then
            return 0
        fi
        echo "ERROR: Xcode's Metal toolchain is unavailable." >&2
        echo "Install it globally with:" >&2
        echo "  DEVELOPER_DIR=$DEVELOPER_DIR xcodebuild -downloadComponent MetalToolchain" >&2
        return 1
    fi

    search_path="$(
        printf '%s' "$component_json" | python3 -c \
            'import json, sys; print(json.load(sys.stdin)["toolchainSearchPath"])'
    )"
    metal_bin="$search_path/Metal.xctoolchain/usr/bin"
    if [ ! -x "$metal_bin/metal" ] || [ ! -x "$metal_bin/metallib" ]; then
        echo "ERROR: Xcode reports Metal installed, but its compiler tools are missing." >&2
        return 1
    fi

    helper_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
    export TANGENT_METAL_TOOLCHAIN_BIN="$metal_bin"
    export PATH="$helper_dir/../toolchain-shims:$PATH"
    hash -r
    echo "Using Xcode Metal component at: $search_path"
}
