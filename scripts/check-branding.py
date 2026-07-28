#!/usr/bin/env python3
"""Gate a release build on Tangent's branding being real.

    ./scripts/check-branding.py            # report status, exit 1 if not ready
    ./scripts/check-branding.py --warn     # report, but always exit 0

A dev build may carry placeholder art and unresolved names. A signed,
notarized, publicly downloadable build may not, and the build itself does not
notice them.

This is the one gateway that decides "is the branding shippable", so release
packaging asks here rather than re-deriving the answer.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
BRANDING_DIR = REPO_ROOT / "tangent-chromium" / "branding"
BRANDING_FILE = BRANDING_DIR / "theme" / "tangent" / "BRANDING"
GENERATED = BRANDING_DIR / "theme" / "GENERATED"

# Fields that must be non-empty and sentinel-free before a public build.
# MAC_TEAM_ID is checked separately: it is blank in Chromium's own file and only
# becomes required once we actually sign (docs/releases.md).
REQUIRED = [
    "COMPANY_FULLNAME",
    "COMPANY_SHORTNAME",
    "PRODUCT_FULLNAME",
    "PRODUCT_SHORTNAME",
    "COPYRIGHT",
    "MAC_BUNDLE_ID",
    "MAC_CREATOR_CODE",
]

SENTINEL = "TODO-DECIDE"


def parse_branding(path: Path) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.partition("=")
        fields[key.strip()] = value.strip()
    return fields


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--warn", action="store_true",
                    help="report problems but exit 0 (for dev builds)")
    ap.add_argument("--require-team-id", action="store_true",
                    help="also require MAC_TEAM_ID (needed to sign)")
    args = ap.parse_args()

    problems: list[str] = []

    if not BRANDING_FILE.exists():
        problems.append(f"missing {BRANDING_FILE.relative_to(REPO_ROOT)}")
    else:
        fields = parse_branding(BRANDING_FILE)
        for key in REQUIRED:
            value = fields.get(key, "")
            if not value:
                problems.append(f"BRANDING: {key} is empty")
            elif SENTINEL in value:
                problems.append(f"BRANDING: {key} still carries a {SENTINEL} sentinel")
        if args.require_team_id and not fields.get("MAC_TEAM_ID"):
            problems.append(
                "BRANDING: MAC_TEAM_ID is empty (needs the Apple Developer team)")

    # Placeholder artwork.
    if not GENERATED.exists():
        problems.append(
            "branding assets have never been generated "
            "(run ./scripts/make-icons.py)")
    elif "placeholder: yes" in GENERATED.read_text():
        problems.append(
            "branding assets are PLACEHOLDERS "
            "(rerun ./scripts/make-icons.py with real artwork)")

    # Asset completeness is make-icons.py's authority; ask it rather than
    # duplicating the manifest here.
    verify = subprocess.run(
        [sys.executable, str(REPO_ROOT / "scripts" / "make-icons.py"), "--verify"],
        capture_output=True, text=True,
    )
    if verify.returncode != 0:
        for line in verify.stdout.splitlines():
            if line.startswith(" M "):
                problems.append(f"missing asset:{line[2:]}")

    if not problems:
        print("Branding is release-ready.")
        return 0

    label = "WARNING" if args.warn else "ERROR"
    print(f"{label}: branding is not release-ready:", file=sys.stderr)
    for p in problems:
        print(f"  - {p}", file=sys.stderr)
    print("\nSee docs/releases.md.", file=sys.stderr)
    return 0 if args.warn else 1


if __name__ == "__main__":
    sys.exit(main())
