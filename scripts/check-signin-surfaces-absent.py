#!/usr/bin/env python3
"""Assert the SHIPPED history WebUI bundle carries no history-sync promo.

Tangent removes Google sign-in and Sync surfaces with a build-time source patch
(`tangent-chromium/patches/remove-profile-signin-sync-surfaces.py` drops
`import './history_sync_promo.js'` from `resources/history/app.ts`, the
eligibility method, the element from `app.html.ts`, and the module's
`ts_files`/`css_files` entries from `resources/history/BUILD.gn`). Nothing then
imports the module, rollup tree-shakes it out of the bundle, and because the
sources left the build graph entirely, re-adding the import alone breaks the
build instead of quietly shipping the promo again.

That makes "Tangent ships no history-sync promo" a property of a BUILT
ARTIFACT, so this reads the artifact. A query in a running browser is weaker:
it proves that the element did not register on one page load, and says nothing
about a module that ships but registers lazily, under a different tag, or
behind a flag.
"""

from __future__ import annotations

import argparse
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402

# Relative to the GN out directory. Both the rollup output and the minified
# output are checked: identifiers survive in the former, and the custom-element
# TAG NAME is a string literal, so it survives minification in the latter.
BUNDLES = (
    "gen/chrome/browser/resources/history/bundled/history.rollup.js",
    "gen/chrome/browser/resources/history/minified/history.rollup.js",
)

# Absence is the product guarantee.
FORBIDDEN = (
    "history-sync-promo",
    "history_sync_promo",
    "onTurnOnSyncClick_",
    "onTurnOnHistorySyncClick_",
)

# Presence proves we are reading a REAL history bundle. Without this, an empty,
# truncated, or renamed artifact would satisfy every "not present" assertion
# above and the check would pass by reading nothing.
# `history-synced-device-manager` is an element that shares the bundle with the
# promo and must keep shipping, so a bundle stripped of far more than the promo
# cannot read as a pass.
REQUIRED_MARKERS = (
    "history-app",
    "history-synced-device-manager",
    "customElements.define",
)

# The source patch whose effect this checker verifies. If a bundle predates the
# patch file, the bundle was built from sources the current patch never touched
# and every verdict below is about a stale artifact.
PATCH_FILE = (
    pathlib.Path(__file__).resolve().parent.parent
    / "tangent-chromium"
    / "patches"
    / "remove-profile-signin-sync-surfaces.py"
)


def check(out_dir: pathlib.Path) -> list[str]:
    """Return a list of problems; empty means the guarantee holds."""
    problems: list[str] = []
    for relative in BUNDLES:
        bundle = out_dir / relative
        if not bundle.is_file():
            problems.append(
                f"{relative}: missing. The history WebUI bundle must exist for "
                f"this check to mean anything; build `chrome` first."
            )
            continue
        text = bundle.read_text(encoding="utf-8", errors="replace")
        for marker in REQUIRED_MARKERS:
            if marker not in text:
                problems.append(
                    f"{relative}: expected marker {marker!r} is absent, so this "
                    f"is not a usable history bundle and the absence checks "
                    f"below would pass vacuously."
                )
        for token in FORBIDDEN:
            if token in text:
                problems.append(
                    f"{relative}: ships {token!r}. Tangent removes Google "
                    f"sign-in and Sync surfaces; see "
                    f"tangent-chromium/patches/remove-profile-signin-sync-surfaces.py."
                )
    return problems


def check_freshness(
    out_dir: pathlib.Path, patch_file: pathlib.Path = PATCH_FILE
) -> list[str]:
    """Return problems if any bundle predates the source patch.

    The patch is applied to the Chromium tree by apply-wiring.py, OUTSIDE the
    ninja graph, so `ninja chrome` after editing the patch does not re-apply
    it. A bundle older than the patch file was therefore built from sources
    the current patch never produced, and a green verdict about it would be a
    verdict about a stale artifact. Standalone runs get an explicit ERROR
    instead of that silent green; test-all.sh passes --assume-fresh because it
    invokes this checker immediately after building `chrome`.
    """
    problems: list[str] = []
    if not patch_file.is_file():
        return [
            f"{patch_file}: source patch not found; cannot establish that the "
            f"bundles were built from patched sources."
        ]
    patch_mtime = patch_file.stat().st_mtime
    for relative in BUNDLES:
        bundle = out_dir / relative
        if not bundle.is_file():
            continue  # check() already reports the missing bundle.
        if bundle.stat().st_mtime < patch_mtime:
            problems.append(
                f"{relative}: STALE. Bundle is older than "
                f"{patch_file.name}; rebuild `chrome` (re-applying the patch "
                f"via apply-wiring.py if it changed) before trusting this "
                f"check."
            )
    return problems


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out-dir",
        type=pathlib.Path,
        default=shared_chromium_dir(pathlib.Path(__file__).resolve().parent.parent)
        / "src"
        / "out"
        / "Tangent",
        help="GN output directory containing the generated resources.",
    )
    parser.add_argument(
        "--assume-fresh",
        action="store_true",
        help="Skip the bundle-vs-patch mtime staleness check. Pass only when "
        "the caller just built `chrome` (test-all.sh does).",
    )
    args = parser.parse_args()

    problems = check(args.out_dir)
    if not args.assume_fresh:
        problems += check_freshness(args.out_dir)
    if problems:
        print("Tangent sign-in surface check FAILED:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1
    print(f"Sign-in surfaces absent from {len(BUNDLES)} shipped history bundles.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
