#!/usr/bin/env python3
"""Whether the gallery at tangent://surfaces draws the account sheet as it is.

  compare_account_pages.py KEPT SHOWN

KEPT is tangent-ui/src/frame/account_pages.json, SHOWN is what the sheet's own
test has just seen. Places may differ a little: fonts measure differently from
one macOS to the next.
"""

import json
import sys

SLACK = 4


def differ(kept, shown, where):
    if isinstance(kept, dict) and isinstance(shown, dict):
        for key in sorted(kept.keys() | shown.keys()):
            if key not in kept or key not in shown:
                return f"{where}: {key} is only in {'the sheet' if key in shown else 'the gallery'}"
            if found := differ(kept[key], shown[key], f"{where}.{key}"):
                return found
        return None
    if isinstance(kept, list) and isinstance(shown, list):
        if len(kept) != len(shown):
            return f"{where}: {len(kept)} in the gallery, {len(shown)} in the sheet"
        for at, pair in enumerate(zip(kept, shown)):
            name = pair[1].get("name", at) if isinstance(pair[1], dict) else at
            if found := differ(*pair, f"{where}[{name}]"):
                return found
        return None
    place = any(part in where for part in (".at[", ".rules[", ".height", ".content", ".line"))
    if place and isinstance(kept, (int, float)) and abs(kept - shown) <= SLACK:
        return None
    return None if kept == shown else f"{where}: {kept!r} in the gallery, {shown!r} in the sheet"


def main():
    kept, shown = (json.load(open(path, encoding="utf-8")) for path in sys.argv[1:3])
    if found := differ(kept, shown, "pages"):
        sys.exit(f"The gallery shows the account sheet differently. {found}\nRun scripts/test-account-sheet.sh --write")


if __name__ == "__main__":
    main()
