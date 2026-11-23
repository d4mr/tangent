#!/usr/bin/env python3
"""Fail if Tangent code mutates a TabStripModel outside a workspace gateway.

A tab's order, activation and lifetime each have one writer
(docs/authority-style.md). A direct TabStripModel call from a controller skips
the coordinator's refusal while a rebind or a reducer is running, and it looks
identical to the gateway's own call in review. So the mutators may appear only
in the files that are the gateways, plus the listed birth rollbacks: a function
closing the tab it just created with the wrong identity, which cannot go
through a gateway because identity is what failed.

An exception names its file, mutator and exact count, so a second call in that
file fails, and so does an exception nothing needs any more.
"""

from __future__ import annotations

import pathlib
import re
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
BROWSER = REPO / "tangent-chromium" / "browser"

MUTATORS = (
    "ActivateTabAt",
    "AddWebContents",
    "AppendWebContents",
    "CloseAllTabs",
    "CloseWebContentsAt",
    "DetachAndDeleteWebContentsAt",
    "DetachWebContentsAtForInsertion",
    "DiscardWebContents",
    "DiscardWebContentsAt",
    "InsertWebContentsAt",
    "MoveGroupTo",
    "MoveSelectedTabsTo",
    "MoveWebContentsAt",
    "ReplaceWebContentsAt",
    "SetTabPinned",
)
CALL = re.compile(r"\b(" + "|".join(MUTATORS) + r")\s*\(")
LINE_COMMENT = re.compile(r"//.*$", re.MULTILINE)

GATEWAYS = frozenset({
    "extensions/tangent_tab_list_gateway.cc",
    "extensions/tangent_tab_list_gateway.h",
    "tabs/tangent_presenter_manager.cc",
    "workspace/tangent_workspace_service.cc",
})
BIRTH_ROLLBACKS = {
    ("ui/views/tangent_browser_view_commands.cc", "CloseWebContentsAt"): 1,
    ("ui/views/tangent_saved_tabs_controller.cc", "CloseWebContentsAt"): 1,
}


def is_test(path: str) -> bool:
    name = path.rsplit("/", 1)[-1]
    return (
        path.startswith("test/")
        or "_unittest" in name
        or "_browsertest" in name
        or "_fuzzer" in name
    )


def check(files: dict[str, str]) -> list[str]:
    """Problems in `files` (browser-relative path -> text); empty means clean."""
    problems: list[str] = []
    for gateway in sorted(GATEWAYS):
        if gateway not in files:
            problems.append(f"{gateway}: listed gateway is missing")
    counts: dict[tuple[str, str], int] = {}
    for path, text in sorted(files.items()):
        if path in GATEWAYS or is_test(path):
            continue
        code = LINE_COMMENT.sub("", text)
        for match in CALL.finditer(code):
            key = (path, match.group(1))
            counts[key] = counts.get(key, 0) + 1
    for (path, mutator), count in sorted(counts.items()):
        allowed = BIRTH_ROLLBACKS.get((path, mutator), 0)
        if count > allowed:
            problems.append(
                f"{path}: {count} direct {mutator} call(s), {allowed} allowed. "
                "Go through TangentWorkspaceService."
            )
    for (path, mutator), allowed in sorted(BIRTH_ROLLBACKS.items()):
        if counts.get((path, mutator), 0) != allowed:
            problems.append(
                f"{path}: listed birth rollback {mutator} is gone; "
                "remove the exception."
            )
    return problems


def read_tree() -> dict[str, str]:
    return {
        path.relative_to(BROWSER).as_posix(): path.read_text(encoding="utf-8")
        for pattern in ("*.cc", "*.mm", "*.h")
        for path in BROWSER.rglob(pattern)
    }


def main() -> int:
    problems = check(read_tree())
    for problem in problems:
        print(f"ERROR: {problem}", file=sys.stderr)
    if problems:
        return 1
    print("TabStripModel mutations stay inside the workspace gateways.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
