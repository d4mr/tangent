#!/bin/bash
# Run the actual sidebar tree and scroll input without Chromium, a window,
# onboarding, display configuration, or access to a browser profile.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../tangent-ui"
# Resolve both tools under the project pin, even when a wrapper is on PATH.
RUSTC="$(rustup which rustc)"
export RUSTC
exec nice -n 10 "$(rustup which cargo)" test --locked --profile ship --lib \
    frame::secant_sidebar::drag_drop_tests::sidebar_scroll_cost \
    -- --exact --ignored --nocapture
