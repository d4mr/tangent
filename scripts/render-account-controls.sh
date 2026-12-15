#!/bin/bash
# Re-export the shared Secant surfaces for the AppKit credential sheet.
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d "${TMPDIR:-/tmp}/tangent-art.XXXXXX")
trap 'rm -rf "$work"' EXIT
export TANGENT_ACCOUNT_ART="$work"
sips -s format png -Z 1050 tangent-chromium/branding/src/account/sky.webp --out "$work/sky.png" >/dev/null
(
    cd tangent-ui
    export RUSTC
    RUSTC="$(rustup which rustc)"
    nice -n 10 "$(rustup which cargo)" test --locked --lib \
        frame::secant_account::render_account_controls -- --exact --ignored
)
cp "$work"/account-{light,dark}.png tangent-chromium/browser/sync/
