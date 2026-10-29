#!/bin/bash
# Render one chrome surface at two git refs and write before | after sheets.
# docs/render-surface.md has the details.
#
#   ./scripts/compare-surface.sh <surface> <before-ref> <after-ref> [--out DIR]
#       [any render-surface.sh option: --theme A,B --frames N --dt MS --state f.json --full ...]
#
# Both refs build in ONE reusable worktree at a fixed path ($TANGENT_COMPARE_DIR,
# default /tmp/tangent-compare) with its own target dir, so after the first run
# only tangent-ui recompiles per ref. Both sides use this checkout's harness
# (overlaid onto each ref, so fixtures and compositing are identical) and this
# checkout's gpui-fork / gpui-component.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"

if [ "$#" -lt 3 ]; then
    sed -n '2,12p' "$0" >&2
    exit 2
fi
SURFACE="$1"
BEFORE_REF="$2"
AFTER_REF="$3"
shift 3

OUT=""
PASS=()
while [ "$#" -gt 0 ]; do
    case "$1" in
        --out) OUT="$2"; shift 2 ;;
        *) PASS+=("$1"); shift ;;
    esac
done

ROOT="${TANGENT_COMPARE_DIR:-/tmp/tangent-compare}"
SLOT="$ROOT/tree"
OUT="${OUT:-$ROOT/sheets/$SURFACE}"
BEFORE_SHA="$(git -C "$PROJECT_ROOT" rev-parse --verify "$BEFORE_REF^{commit}")"
AFTER_SHA="$(git -C "$PROJECT_ROOT" rev-parse --verify "$AFTER_REF^{commit}")"

# One compare at a time: the slot is a single checkout.
mkdir -p "$ROOT"
if [ -z "${TANGENT_COMPARE_LOCKED:-}" ]; then
    status=0
    env TANGENT_COMPARE_LOCKED=1 lockf -t 0 "$ROOT/.lock" "$0" "$SURFACE" "$BEFORE_REF" "$AFTER_REF" \
        --out "$OUT" ${PASS[@]+"${PASS[@]}"} || status=$?
    if [ "$status" -eq 75 ]; then
        echo "compare-surface: another compare holds $ROOT/.lock; wait for it or set TANGENT_COMPARE_DIR" >&2
    fi
    exit "$status"
fi

if [ ! -e "$SLOT/.git" ]; then
    git -C "$PROJECT_ROOT" worktree add --detach "$SLOT" "$BEFORE_SHA" >&2
fi
for dep in gpui-fork gpui-component; do
    ln -sfn "$PROJECT_ROOT/$dep" "$SLOT/$dep"
done

# The harness files, taken from this checkout and overlaid on every ref.
HARNESS_FILES=(
    tangent-ui/src/frame/render_test_harness.rs
    tangent-ui/examples/render_surface.rs
    tangent-ui/examples/render_surface_clock.c
    scripts/render-surface.sh
)

render_ref() {
    local sha="$1" label="$2"
    git -C "$SLOT" checkout --quiet --force --detach "$sha"
    git -C "$SLOT" clean -fdq -- tangent-ui/src tangent-ui/examples scripts
    for file in "${HARNESS_FILES[@]}"; do
        mkdir -p "$(dirname "$SLOT/$file")"
        cp "$PROJECT_ROOT/$file" "$SLOT/$file"
    done
    # A ref from before the harness landed: wire the module and feature in.
    python3 - "$SLOT/tangent-ui" "$PROJECT_ROOT/tangent-ui/Cargo.toml" <<'PY'
import pathlib, re, sys
ui = pathlib.Path(sys.argv[1])
frame = ui / "src/frame.rs"
text = frame.read_text()
if "render_test_harness" not in text:
    text = re.sub(r"pub mod render_harness;", "pub mod render_test_harness;", text)
if "render_test_harness" not in text:
    text = text.replace("\nmod sections;", '\n#[cfg(feature = "render-harness")]\npub mod render_test_harness;\nmod sections;', 1)
frame.write_text(text)
# The harness's optional dependencies and its feature, exactly as this
# checkout declares them: drop the ref's copies, then add ours.
ours = pathlib.Path(sys.argv[2]).read_text().splitlines()
deps = [line for line in ours if "optional = true" in line and line.split()[0] in ("image", "gpui_apple")]
feature = next(line for line in ours if line.startswith("render-harness ="))
cargo = ui / "Cargo.toml"
lines = [line for line in cargo.read_text().splitlines()
         if not (line.split() and line.split()[0] in ("image", "gpui_apple") and "optional = true" in line)
         and not line.startswith("render-harness =")]
text = "\n".join(lines) + "\n"
text = re.sub(r"(?m)^\[dependencies\]\n", lambda match: match.group(0) + "\n".join(deps) + "\n", text, count=1)
if "[features]" in text:
    text = text.replace("[features]", "[features]\n" + feature, 1)
else:
    text = text.replace("[dev-dependencies]", "[features]\n" + feature + "\n\n[dev-dependencies]", 1)
if "name = \"render_surface\"" not in text:
    text = text.replace("[dev-dependencies]", '[[example]]\nname = "render_surface"\nrequired-features = ["render-harness"]\n\n[dev-dependencies]', 1)
cargo.write_text(text)
PY
    rm -rf "$ROOT/shots/$label"
    CARGO_TARGET_DIR="$ROOT/target" "$SLOT/scripts/render-surface.sh" "$SURFACE" \
        --out "$ROOT/shots/$label" ${PASS[@]+"${PASS[@]}"} >/dev/null
}

echo "compare-surface: rendering $BEFORE_REF ($BEFORE_SHA)" >&2
render_ref "$BEFORE_SHA" before
echo "compare-surface: rendering $AFTER_REF ($AFTER_SHA)" >&2
render_ref "$AFTER_SHA" after

# Compose with the binary just built (identical harness on both sides).
"$ROOT/target/debug/examples/render_surface" --compose \
    "$ROOT/shots/before" "$ROOT/shots/after" --out "$OUT" \
    --labels "before  $BEFORE_REF  ${BEFORE_SHA:0:9}" "after  $AFTER_REF  ${AFTER_SHA:0:9}"
