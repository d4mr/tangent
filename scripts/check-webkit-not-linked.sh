#!/usr/bin/env bash
# WebKit.framework must never be a load command of anything Tangent ships.
#
# Chromium's helpers enter the Seatbelt sandbox (chrome_exe_main_mac.cc:172)
# BEFORE they dlopen the framework (line 211). A WebKit load command there
# would make every renderer, GPU and utility process load WebKit inside its
# sandbox. The browser process alone reaches WebKit, at runtime, through dlopen
# and NSClassFromString (tangent-chromium/browser/webkit/tangent_webkit_loader).
#
# A binary fails if it links WebKit.framework, or if it has an undefined
# Objective-C WK* class: `[WKWebView class]` in source would autolink it.
#
#   scripts/check-webkit-not-linked.sh              scan out/Tangent
#   scripts/check-webkit-not-linked.sh <out-dir>    scan that build
#   scripts/check-webkit-not-linked.sh --self-test  prove the check can fail

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

is_macho() {
    local magic
    magic="$(LC_ALL=C head -c 4 "$1" 2>/dev/null | od -An -tx1 | tr -d ' \n')"
    case "$magic" in
        cffaedfe | feedfacf | cafebabe | bebafeca | cefaedfe | feedface) return 0 ;;
        *) return 1 ;;
    esac
}

# Prints each violation in one binary. Fails if there is one, or if the tools
# could not read the binary: a scan that didn't happen is not a pass.
scan_binary() {
    local binary="$1" probe links undefined found=0
    # otool reads "name(member)" as an archive member, and every Chromium
    # helper is named "... Helper (Kind)". A link with a plain name avoids it.
    probe="$PROBE_DIR/binary"
    ln -sf "$binary" "$probe"
    if ! links="$(xcrun otool -L "$probe" 2>&1)"; then
        echo "UNREADABLE (otool): $binary"
        return 1
    fi
    if ! undefined="$(xcrun nm -u "$probe" 2>&1)"; then
        echo "UNREADABLE (nm): $binary"
        return 1
    fi
    if grep -q '/WebKit\.framework/' <<<"$links"; then
        echo "LINKS WebKit.framework: $binary"
        found=1
    fi
    if grep -Eq '_OBJC_(META)?CLASS_\$_WK[A-Z]' <<<"$undefined"; then
        echo "REFERENCES a WebKit class: $binary"
        grep -E '_OBJC_(META)?CLASS_\$_WK[A-Z]' <<<"$undefined" | sed -n 1,5p | sed 's/^/    /'
        found=1
    fi
    return "$found"
}

self_test() {
    local dir clean linked classref helper output
    dir="$PROBE_DIR/fixtures"
    mkdir "$dir"
    clean="$dir/clean.dylib"
    linked="$dir/linked.dylib"
    classref="$dir/classref.dylib"

    cat >"$dir/clean.m" <<'EOF'
#import <Foundation/Foundation.h>
Class TangentClean(void) { return NSClassFromString(@"WKWebView"); }
EOF
    cat >"$dir/classref.m" <<'EOF'
#import <Foundation/Foundation.h>
__attribute__((objc_root_class)) @interface WKWebView
+ (Class)class;
@end
Class TangentRef(void) { return [WKWebView class]; }
EOF
    xcrun clang -dynamiclib -fobjc-arc -framework Foundation \
        "$dir/clean.m" -o "$clean"
    xcrun clang -dynamiclib -fobjc-arc -framework Foundation -framework WebKit \
        -Wl,-needed_framework,WebKit "$dir/clean.m" -o "$linked"
    xcrun clang -dynamiclib -fobjc-arc -framework Foundation \
        -Wl,-undefined,dynamic_lookup "$dir/classref.m" -o "$classref"

    is_macho "$clean" || { echo "self-test: fixture is not Mach-O"; return 1; }
    is_macho "$dir/clean.m" && { echo "self-test: source read as Mach-O"; return 1; }
    scan_binary "$clean" >/dev/null ||
        { echo "self-test: a clean binary failed"; return 1; }
    scan_binary "$linked" >/dev/null &&
        { echo "self-test: a WebKit-linked binary passed"; return 1; }
    scan_binary "$classref" >/dev/null &&
        { echo "self-test: an undefined WK class passed"; return 1; }
    scan_binary "$dir/clean.m" >/dev/null 2>&1 &&
        { echo "self-test: an unreadable file passed"; return 1; }
    # Named as Chromium names its helpers: the scan must read it, not trip.
    helper="$dir/Tangent Helper (Renderer)"
    cp "$linked" "$helper"
    output="$(scan_binary "$helper" || true)"
    grep -q '^LINKS' <<<"$output" ||
        { echo "self-test: a helper-named binary was not read"; return 1; }
    # A whole build, read by the bash of macOS, which test machines may have
    # no other than.
    local out="$dir/out" framework
    framework="$out/Tangent.app/Contents/Frameworks/Tangent Framework.framework"
    helper="$out/Tangent Helper.app/Contents/MacOS"
    mkdir -p "$framework" "$helper"
    cp "$clean" "$framework/Tangent Framework.dylib"
    cp "$clean" "$helper/Tangent Helper"
    output="$(/bin/bash "${BASH_SOURCE[0]}" "$out" 2>&1)" &&
        grep -q '^WebKit is not linked into any of 2 binaries' <<<"$output" ||
        { echo "self-test: a clean build failed: $output"; return 1; }
    cp "$linked" "$helper/Tangent Helper"
    /bin/bash "${BASH_SOURCE[0]}" "$out" >/dev/null 2>&1 &&
        { echo "self-test: a build with a WebKit-linked helper passed"; return 1; }
    echo "check-webkit-not-linked self-test passed."
}

PROBE_DIR="$(mktemp -d)"
# The bash of macOS ends with the trap's status when it can't read the script,
# so a scan that broke would pass. Only the last line below says it is done.
finished=0
leave() {
    local status=$?
    rm -rf "$PROBE_DIR"
    if [ "$finished" -eq 0 ] && [ "$status" -eq 0 ]; then
        status=1
    fi
    exit "$status"
}
trap leave EXIT

if [ "${1:-}" = "--self-test" ]; then
    self_test
    finished=1
    exit 0
fi

OUT_DIR="${1:-$REPO_ROOT/chromium/src/out/Tangent}"
shopt -s nullglob
apps=("$OUT_DIR"/*.app)
shopt -u nullglob
if [ "${#apps[@]}" -eq 0 ]; then
    echo "check-webkit-not-linked: no app bundle in $OUT_DIR" >&2
    exit 1
fi

# Not find -L: Versions/Current and the framework's top-level links lead to
# the same files. (No comment inside <( ): an apostrophe there is an open quote
# to the bash of macOS.)
binaries=()
while IFS= read -r candidate; do
    if is_macho "$candidate"; then
        binaries+=("$candidate")
    fi
done < <(
    {
        find "$OUT_DIR" -maxdepth 1 -type f -name '*.dylib'
        for app in "${apps[@]}"; do
            find "$app" -type f \( -name '*.dylib' -o -perm -u+x \)
        done
    } | LC_ALL=C sort -u
)

if [ "${#binaries[@]}" -eq 0 ]; then
    echo "check-webkit-not-linked: no Mach-O binaries in $OUT_DIR" >&2
    exit 1
fi

# The binaries the rule exists for must have been among those scanned.
framework_seen=0
helper_seen=0
for binary in "${binaries[@]}"; do
    case "$binary" in
        *" Framework.framework/"*) framework_seen=1 ;;
        *" Helper"*.app/Contents/MacOS/*) helper_seen=1 ;;
    esac
done
if [ "$framework_seen" -eq 0 ] || [ "$helper_seen" -eq 0 ]; then
    echo "check-webkit-not-linked: framework or helper binary not found in $OUT_DIR" >&2
    exit 1
fi

failed=0
for binary in "${binaries[@]}"; do
    if ! scan_binary "$binary"; then
        failed=1
    fi
done
if [ "$failed" -ne 0 ]; then
    echo "check-webkit-not-linked: WebKit must be reached through dlopen in the browser process only." >&2
    exit 1
fi
echo "WebKit is not linked into any of ${#binaries[@]} binaries."
finished=1
