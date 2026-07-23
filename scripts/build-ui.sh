#!/bin/bash
# Build Tangent's Rust/GPUI chrome with the repo-pinned Rust toolchain.
# Any arguments are forwarded to `cargo build`; the default is --release.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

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
exec "$CARGO_BIN" build "$@"
