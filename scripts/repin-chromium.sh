#!/bin/bash
# Move an existing Chromium checkout to a new stable tag and re-wire it.
#
# Usage: ./scripts/repin-chromium.sh NEW_TAG       e.g. 156.0.8078.74
#
# The procedure (docs/chromium-upgrade.md) as one command, run against the
# ONE shared tree every checkout builds in (scripts/lib/chromium_tree.py),
# under the machine's build lock:
#   1. Refuse while the tree is being built or run.
#   2. Save every stock-file edit the checkout carries to
#      chromium/prepin-<old tag>.diff (beside the tree's src/), then restore
#      the tracked tree to pristine. Wiring is reproducible from this repo, so
#      the tree is wiped rather than migrated; the diff is only insurance.
#   3. Fetch the tag shallowly, check it out, and `gclient sync -D --no-history`.
#   4. Run scripts/chromium-drift-report.py against the pristine new tree. If
#      any tuple drifted, STOP: the tree stays pristine at the new tag and the
#      report is the re-anchoring worklist. Fix the tuples, then re-run this
#      script (it is idempotent: steps 2-3 are no-ops on a pristine tree that
#      is already at the tag).
#   5. Otherwise point the tree at this checkout (link-tangent.sh), then prove
#      the result reproducible (check-wiring-complete.py).
#
# Building is deliberately NOT part of this script: follow it with
# ./scripts/build-chromium.sh chrome and scripts/test-all.sh.
set -euo pipefail

NEW_TAG="${1:-}"
if [[ ! "$NEW_TAG" =~ ^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "Usage: $0 NEW_TAG   (a Chromium stable tag such as 156.0.8078.74)" >&2
    exit 2
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

# shellcheck source=scripts/lib/chromium-tree.sh
source "$SCRIPT_DIR/lib/chromium-tree.sh"
tangent_hold_build_lock "$SCRIPT_DIR/repin-chromium.sh" "$@"
tangent_chromium_tree "$PROJECT_ROOT"
export PATH="$DEPOT_TOOLS:$PATH"

if [ ! -d "$CHROMIUM_SRC/.git" ]; then
    echo "ERROR: no Chromium checkout at $CHROMIUM_SRC; use ./scripts/fetch-chromium.sh" >&2
    exit 1
fi

# 1. A build or a running instance holds files this script rewrites. The
#    build lock (held above) rules out builds from every checkout.
if pgrep -f "$CHROMIUM_SRC/out/" >/dev/null; then
    echo "ERROR: a Tangent instance from the shared tree is running." >&2
    echo "       Quit it (by PID) and re-run." >&2
    exit 1
fi

cd "$CHROMIUM_SRC"
OLD_VERSION="$(sed -n 's/^MAJOR=//p;s/^MINOR=//p;s/^BUILD=//p;s/^PATCH=//p' chrome/VERSION | paste -sd. -)"
echo "=== Re-pin Chromium $OLD_VERSION -> $NEW_TAG ==="

# 2. Save, then wipe, the stock edits. Untracked stock files are not ours to
#    delete: the tree links are expected, anything else stops here.
if ! git diff --quiet; then
    BACKUP="$CHROMIUM_DIR/prepin-$OLD_VERSION.diff"
    git diff > "$BACKUP"
    echo "Saved the checkout's stock edits to $BACKUP"
    git checkout -- .
fi
UNTRACKED="$(python3 - "$SCRIPT_DIR" "$CHROMIUM_SRC" <<'EOF'
import importlib.util, sys
from pathlib import Path
scripts = Path(sys.argv[1])
spec = importlib.util.spec_from_file_location(
    "check_wiring_complete", scripts / "check-wiring-complete.py")
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
root = scripts.parent
_, untracked = checker.checkout_stock_changes(Path(sys.argv[2]))
linked = set(checker.declared_links(root))
print("\n".join(path for path in untracked if path not in linked))
EOF
)"
if [ -n "$UNTRACKED" ]; then
    echo "ERROR: untracked files in the Chromium checkout that are not tree links:" >&2
    echo "$UNTRACKED" | sed 's/^/  /' >&2
    echo "       Move or delete them, then re-run." >&2
    exit 1
fi

# 3. Fetch and sync the new tag.
if [ "$OLD_VERSION" != "$NEW_TAG" ]; then
    git fetch --depth 1 origin "refs/tags/$NEW_TAG:refs/tags/$NEW_TAG"
    git checkout --quiet "tags/$NEW_TAG"
fi
gclient sync -D --no-history

# 4. Re-anchoring worklist, computed against the pristine new tree.
if ! python3 "$SCRIPT_DIR/chromium-drift-report.py" "$CHROMIUM_SRC"; then
    echo "" >&2
    echo "STOP: the wiring drifted at $NEW_TAG. The checkout is pristine at the new tag." >&2
    echo "      Re-anchor the tuples above (docs/chromium-upgrade.md), then re-run:" >&2
    echo "      $0 $NEW_TAG" >&2
    exit 1
fi

# 5. Link, wire, and prove the wired tree reproducible from this repo.
"$SCRIPT_DIR/link-tangent.sh"
python3 "$SCRIPT_DIR/check-wiring-complete.py"

# 6. The agent endpoint classifies every DevTools command by name and fails
#    closed on the rest (docs/agent-endpoint.md). A new tag's protocol must be
#    vendored and classified before anything is built against it.
if ! python3 "$SCRIPT_DIR/vendor-cdp-protocol.py" --check --chromium-src "$CHROMIUM_SRC"; then
    echo "" >&2
    echo "STOP: the DevTools protocol changed at $NEW_TAG. Run" >&2
    echo "      scripts/vendor-cdp-protocol.py --chromium-src $CHROMIUM_SRC," >&2
    echo "      then classify what changed until tangent-ui's agent tests pass." >&2
    exit 1
fi

echo ""
echo "=== Chromium $NEW_TAG is wired. Next: ./scripts/build-chromium.sh chrome, then scripts/test-all.sh ==="
