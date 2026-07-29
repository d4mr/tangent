#!/bin/bash
# The ONE gateway from source to a shippable Tangent artifact.
#
# Rust dylib -> Chromium official build -> bundle -> sign -> notarise -> DMG,
# in that order, as a single command that either produces a signed artifact or
# fails loudly having produced nothing.
#
# Why one gateway rather than documented steps: a release assembled by a human
# following a checklist is a release where step 4 can be skipped on the night
# it matters. Every gate below has already caught something in this repo --
# the branding sentinels, the version monotonicity, the wiring completeness --
# and each was found by a script, not by a reader.
#
# It is deliberately FAIL-CLOSED and non-resumable. A half-signed bundle is
# worse than no bundle: it looks finished. If a step fails, the output tree is
# removed rather than left for someone to "just finish by hand".
#
# STATUS: not yet runnable end to end. Blocked on W6 (the Rust dylib must live
# inside the versioned framework before an official build can find it) and on
# an Apple Developer account (D1). The gates below all work today, which is why
# they run FIRST -- the cheap checks fail in seconds rather than after an hour
# of compiling.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
OUT_DIR="${TANGENT_RELEASE_OUT:-$PROJECT_ROOT/chromium/src/out/Release}"
SIGNED_DIR="$OUT_DIR/signed"

fail() {
    echo "ERROR: $*" >&2
    exit 1
}

# --- Gates. Cheap, offline, and first. -------------------------------------
# Ordering is the point: every one of these can fail in under a second, and
# discovering a branding sentinel after a multi-hour official build is the
# specific waste this ordering exists to prevent.

echo "==> Gate: branding is release-ready"
python3 "$SCRIPT_DIR/check-branding.py"

echo "==> Gate: version is well-formed and ahead of every release tag"
python3 "$SCRIPT_DIR/tangent-version.py" --check

echo "==> Gate: no Chromium edit exists only on this machine"
# A release built from uncaptured fork divergence is unreproducible: the exact
# bytes shipped could never be rebuilt from the repo.
python3 "$PROJECT_ROOT/scripts/check-wiring-complete.py" 2>/dev/null \
    || fail "wiring completeness check failed (or is missing on this branch)"

echo "==> Gate: signing identity"
: "${TANGENT_SIGNING_IDENTITY:?set TANGENT_SIGNING_IDENTITY to the Developer ID Application identity}"

VERSION="$(python3 "$SCRIPT_DIR/tangent-version.py")"
echo "==> Packaging Tangent $VERSION"

# --- Build ------------------------------------------------------------------
# The Rust chrome first: it is minutes, not hours, and a Rust compile error
# found after Chromium links is an hour thrown away.

echo "==> Building the Rust chrome"
"$SCRIPT_DIR/build-ui.sh" --release

echo "==> Building Chromium (official)"
[ -f "$OUT_DIR/args.gn" ] || fail "$OUT_DIR/args.gn missing — configure it from scripts/release-args.gn first"
(cd "$PROJECT_ROOT/chromium/src" && autoninja -C "$OUT_DIR" chrome chrome/installer/mac)

# The build script's exit code is not trustworthy on its own; the log is.
# (See CONTRIBUTING: it can exit 0 while the log shows failure.)
if grep -Eq '(^FAILED:|ninja: build stopped|finished with an error)' \
        "$OUT_DIR/.ninja_log" 2>/dev/null; then
    fail "the Chromium build log reports a failure despite a zero exit code"
fi

# --- Sign, notarise, staple -------------------------------------------------
# Everything here is Chromium's own pipeline; we supply identity and config.
# Notarisation is a network round-trip to Apple: usually minutes, occasionally
# an hour. It is not a step to discover on launch day.

PACKAGING_DIR="$OUT_DIR/$(python3 - <<'PY'
import os, sys
sys.path.insert(0, os.environ["PROJECT_ROOT"] + "/tangent-chromium/branding")
from tangent_config import _branding
print(_branding()["PRODUCT_FULLNAME"] + " Packaging")
PY
)"
[ -d "$PACKAGING_DIR" ] || fail "packaging dir not found at $PACKAGING_DIR"

rm -rf "$SIGNED_DIR"
trap 'rm -rf "$SIGNED_DIR"; echo "ERROR: packaging failed; removed the partial output tree so nothing half-signed can be mistaken for a release." >&2' ERR

echo "==> Signing and notarising"
"$PACKAGING_DIR/sign_chrome.py" \
    --input "$OUT_DIR" \
    --output "$SIGNED_DIR" \
    --identity "$TANGENT_SIGNING_IDENTITY" \
    --notarize

trap - ERR

echo "==> Verifying the signature the way Gatekeeper will"
# `codesign --verify` is not enough on its own: it checks the signature, not
# whether the system will actually admit the app. spctl is the closer proxy for
# what a downloading user's machine does.
APP="$SIGNED_DIR/$(basename "$OUT_DIR")"
codesign --verify --deep --strict --verbose=2 "$SIGNED_DIR"/*.app
spctl --assess --type execute --verbose "$SIGNED_DIR"/*.app

echo "PASS: Tangent $VERSION packaged and signed into $SIGNED_DIR"
