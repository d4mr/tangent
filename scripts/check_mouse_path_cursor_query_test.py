#!/usr/bin/env python3
"""Prove `check-mouse-path-cursor-query.py` can fail, for every reason it claims."""

from __future__ import annotations

import importlib.util
import pathlib
import sys

MODULE_PATH = pathlib.Path(__file__).resolve().parent / "check-mouse-path-cursor-query.py"
spec = importlib.util.spec_from_file_location("cursor_query", MODULE_PATH)
assert spec and spec.loader
cursor_query = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cursor_query)

HEAD = """- (void)mouseEvent:(NSEvent*)theEvent {
  if (type == NSEventTypeMouseMoved || type == NSEventTypeLeftMouseDragged) {
"""
TAIL = """      [_currentCursor set];
    }
  }
}
"""
STOCK = HEAD + """    if ([self shouldChangeCurrentCursor] &&
        [NSCursor currentSystemCursor] != _currentCursor) {
""" + TAIL
GATED = HEAD + """    if ((self.window.styleMask & NSWindowStyleMaskFullScreen) &&
        [self shouldChangeCurrentCursor] &&
        [NSCursor currentSystemCursor] != _currentCursor) {
""" + TAIL
# The gate in a CLOSED earlier condition does not cover the call.
GATE_ELSEWHERE = HEAD + """    if (self.window.styleMask & NSWindowStyleMaskFullScreen) {
      Log();
    }
    NSCursor* now = [NSCursor currentSystemCursor];
    if (now != _currentCursor) {
""" + TAIL
# A gate that names the mask but does not require it.
NEGATED = GATED.replace("if ((self.window.styleMask", "if (!(self.window.styleMask")
EITHER = GATED.replace("NSWindowStyleMaskFullScreen) &&", "NSWindowStyleMaskFullScreen) ||")

CASES = (
    # (name, text, expected problem count)
    ("gated call", GATED, 0),
    ("stock ungated call", STOCK, 1),
    ("call outside any condition", GATE_ELSEWHERE, 1),
    ("negated gate", NEGATED, 1),
    ("gate or-ed with the rest", EITHER, 1),
    ("second ungated call", GATED + "[NSCursor currentSystemCursor];\n", 1),
    ("comment mention only", GATED.replace(
        "[NSCursor currentSystemCursor]", "self.cursor") +
        "// checking if `currentSystemCursor` diverged\n", 0),
    ("not the mouse path", "", len(cursor_query.REQUIRED_MARKERS)),
)


def main() -> int:
    failures = 0
    for name, text, expected in CASES:
        problems = cursor_query.check(text)
        print(f"  {name}: {len(problems)} problem(s)")
        if len(problems) != expected:
            print(f"FAIL: {name}: expected {expected}, got {problems}",
                  file=sys.stderr)
            failures += 1
    # The real wiring tuple turns stock text into gated text.
    wired, problems = cursor_query.apply_wiring(STOCK)
    if problems or cursor_query.check(wired):
        print(f"FAIL: apply-wiring.py does not gate the stock call: "
              f"{problems or cursor_query.check(wired)}", file=sys.stderr)
        failures += 1
    if failures:
        return 1
    print("check-mouse-path-cursor-query.py fails for every reason it claims.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
