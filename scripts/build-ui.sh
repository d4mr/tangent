#!/bin/bash
# Build Tangent's Rust chrome with the repo-pinned Rust toolchain.
# Any arguments are forwarded to `cargo build`; the default is --release.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
# Wait for cores before the checks below, which must hold when cargo starts.
if [ -z "${TANGENT_CORES:-}" ]; then
    exec python3 "$SCRIPT_DIR/share-cores.py" "$SCRIPT_DIR/build-ui.sh" "$@"
fi
# shellcheck source=scripts/lib/chromium-tree.sh
source "$SCRIPT_DIR/lib/chromium-tree.sh"
tangent_chromium_tree "$PROJECT_ROOT"
TANGENT_OUT_DIR="$CHROMIUM_SRC/out/Tangent"
TANGENT_APP="$TANGENT_OUT_DIR/Tangent.app/Contents/MacOS/Tangent"
TANGENT_DYLIB="$PROJECT_ROOT/tangent-ui/target/release/libtangent_ui.dylib"

# This is the shared Rust-build gateway used directly and by check.sh,
# test-all.sh, and Chromium staging. Replacing/re-signing an mmap'd dylib can
# SIGBUS the live process, so reject before rustup or cargo can mutate it.
TANGENT_LSOF_BIN="$(command -v lsof || true)"
if [ -z "$TANGENT_LSOF_BIN" ]; then
    echo "ERROR: lsof is required for the live-instance safety gate." >&2
    exit 1
fi
TANGENT_RUNNING_PIDS="$(
    {
        "$TANGENT_LSOF_BIN" -n -t "$TANGENT_APP" 2>/dev/null || true
        "$TANGENT_LSOF_BIN" -n -t "$TANGENT_DYLIB" 2>/dev/null || true
    } | sort -u
)"
if [ -n "$TANGENT_RUNNING_PIDS" ]; then
    echo "ERROR: Tangent is running (PID(s): ${TANGENT_RUNNING_PIDS//$'\n'/, })." >&2
    echo "       Quit it before building: rebuilding/re-signing its mmapped chrome dylib can SIGBUS the live process." >&2
    exit 1
fi

# shellcheck source=scripts/lib/xcode-env.sh
source "$SCRIPT_DIR/lib/xcode-env.sh"
tangent_select_xcode

if ! command -v rustup >/dev/null 2>&1; then
    echo "ERROR: rustup is required (https://rustup.rs)." >&2
    exit 1
fi

cd "$PROJECT_ROOT/tangent-ui"

# Ask rustup for both executables while inside tangent-ui so its
# rust-toolchain.toml pin is honored. Exporting RUSTC prevents an unrelated
# rustc earlier on PATH (for example Homebrew's) from shadowing the pin.
CARGO_BIN="$(rustup which cargo)"
export RUSTC
RUSTC="$(rustup which rustc)"

if [ "$#" -eq 0 ]; then
    set -- --release
fi

echo "Using Xcode at: $DEVELOPER_DIR"
echo "Using Rust at: $RUSTC"
# Lowered priority, like build-chromium.sh: nice, plus the macOS utility QoS
# clamp only with TANGENT_BUILD_QOS=utility. tangent-ui/.cargo/config.toml caps
# the job count for every cargo command run in this crate.
if [ "${TANGENT_BUILD_QOS:-}" = "utility" ]; then
    exec nice -n 10 taskpolicy -c utility "$CARGO_BIN" build "$@"
fi
exec nice -n 10 "$CARGO_BIN" build "$@"
