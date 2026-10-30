#!/usr/bin/env python3
"""Fail if a page's mouse path asks the WindowServer for the cursor per event.

Chromium 156 added a workaround to -[RenderWidgetHostViewCocoa mouseEvent:]:
on every mouse move and drag it compares +[NSCursor currentSystemCursor] with
the cursor it set, to undo a reset macOS makes under a fullscreen window's
auto-hidden toolbar. That call is a synchronous WindowServer round trip
(SLSCopyRegisteredCursorImages), and its cost grows over a process's life. On
2026-10-30 it held 37% of a five-hour-old Tangent's main thread through a
DevTools divider drag, which ran at about 2fps; a fresh process paid far
less, so nothing short of a long session showed it.

tangent-chromium/patches/apply-wiring.py gates the query on a fullscreen
window. This check replays that wiring onto the pinned Chromium source
(`git show HEAD:` in the shared tree, so neither the tree's current checkout
nor its build state matters) and requires every currentSystemCursor call in
the file to sit inside a condition that opens by requiring a fullscreen
window, `if ((self.window.styleMask & NSWindowStyleMaskFullScreen) && ...`.
A re-pin that adds another call, or a re-anchor that drops, negates or
or-s away the gate, fails.
"""

from __future__ import annotations

import importlib.util
import pathlib
import re
import subprocess
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent / "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402

REPO = pathlib.Path(__file__).resolve().parent.parent
STOCK_PATH = "content/app_shim_remote_cocoa/render_widget_host_view_cocoa.mm"
WIRING = REPO / "tangent-chromium" / "patches" / "apply-wiring.py"

CALL = re.compile(r"\bcurrentSystemCursor\s*\]")
GATE = "NSWindowStyleMaskFullScreen"
# The gate as a required leading conjunct: a condition that merely names the
# mask (`!(... & mask)`, `(... & mask) || ...`) does not gate the call.
REQUIRED_GATE = re.compile(
    r"if\s*\(\s*\(\s*self\.window\.styleMask\s*&\s*"
    rf"{GATE}\s*\)\s*&&")
# Presence proves the text is the real per-event mouse path. Without these an
# empty or renamed file would pass every "no ungated call" assertion.
REQUIRED_MARKERS = (
    "- (void)mouseEvent:(NSEvent*)theEvent {",
    "type == NSEventTypeLeftMouseDragged",
)


def enclosing_condition(text: str, at: int) -> str | None:
    """The `if (...)` condition still open at `at`, or None."""
    for match in reversed(list(re.finditer(r"\bif\s*\(", text[:at]))):
        depth = 0
        for char in text[match.end() - 1:at]:
            depth += char == "("
            depth -= char == ")"
        if depth > 0:
            return text[match.start():at]
    return None


def check(text: str) -> list[str]:
    """Return a list of problems; empty means the mouse path is gated."""
    problems = [
        f"{STOCK_PATH}: expected marker {marker!r} is absent, so this is not "
        f"the mouse path and the call checks below would pass vacuously."
        for marker in REQUIRED_MARKERS
        if marker not in text
    ]
    for match in CALL.finditer(text):
        line = text.count("\n", 0, match.start()) + 1
        condition = enclosing_condition(text, match.start())
        if condition is None or not REQUIRED_GATE.match(condition):
            problems.append(
                f"{STOCK_PATH}:{line}: +[NSCursor currentSystemCursor] runs "
                f"outside a condition that requires {GATE}. It is a synchronous WindowServer "
                f"round trip; on the per-event mouse path it held DevTools "
                f"drags at about 2fps (see apply-wiring.py)."
            )
    return problems


def apply_wiring(text: str) -> tuple[str, list[str]]:
    """`text` with apply-wiring.py's EDITS for STOCK_PATH applied."""
    spec = importlib.util.spec_from_file_location("apply_wiring", WIRING)
    assert spec and spec.loader
    wiring = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(wiring)
    problems = []
    for rel_path, anchor, insertion, marker in wiring.EDITS:
        if rel_path != STOCK_PATH or marker in text:
            continue
        if anchor not in text:
            problems.append(
                f"{STOCK_PATH}: a wiring anchor is not in the pinned source; "
                f"apply-wiring.py would fail too. Re-anchor it:\n{anchor!r}")
            continue
        text = text.replace(anchor, insertion, 1)
    return text, problems


def main() -> int:
    src = shared_chromium_dir(REPO) / "src"
    try:
        pristine = subprocess.run(
            ["git", "-C", str(src), "show", f"HEAD:{STOCK_PATH}"],
            capture_output=True, text=True, check=True,
        ).stdout
    except (subprocess.CalledProcessError, FileNotFoundError) as error:
        print(f"ERROR: cannot read {STOCK_PATH} from {src}: {error}",
              file=sys.stderr)
        return 1
    wired, problems = apply_wiring(pristine)
    problems += check(wired)
    if problems:
        print("Mouse-path cursor query check FAILED:", file=sys.stderr)
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        return 1
    print("No ungated WindowServer cursor query on the page mouse path.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
