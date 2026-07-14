#!/usr/bin/env python3
"""Apply idempotent upstream compatibility fixes to the pinned Chromium tree."""

from pathlib import Path
import sys


def remove_exact(path: Path, text: str, description: str) -> bool:
    contents = path.read_text()
    if text not in contents:
        return False
    if contents.count(text) != 1:
        raise RuntimeError(f"expected exactly one {description} in {path}")
    path.write_text(contents.replace(text, ""))
    print(f"Applied {description}: {path}")
    return True


def main() -> int:
    chromium_src = Path(sys.argv[1] if len(sys.argv) > 1 else "chromium/src")
    seatbelt_cc = chromium_src / "sandbox/mac/seatbelt.cc"
    seatbelt_h = chromium_src / "sandbox/mac/seatbelt.h"

    if not seatbelt_cc.is_file() or not seatbelt_h.is_file():
        print(f"ERROR: Chromium source not found at {chromium_src}", file=sys.stderr)
        return 1

    # Upstream Chromium change 8025516: Xcode 27 removed Apple's declaration
    # of kSBXProfilePureComputation. Chromium's wrapper constant was unused, so
    # upstream deleted it. Backport that deletion while the repo is pinned to
    # a Chromium snapshot predating the fix.
    remove_exact(
        seatbelt_cc,
        """// Initialize the static member variables.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
const char* Seatbelt::kProfilePureComputation = kSBXProfilePureComputation;
#pragma clang diagnostic pop

""",
        "Chromium macOS 27 seatbelt compatibility fix",
    )
    remove_exact(
        seatbelt_h,
        "  static const char* kProfilePureComputation;\n\n",
        "unused Chromium seatbelt declaration removal",
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
