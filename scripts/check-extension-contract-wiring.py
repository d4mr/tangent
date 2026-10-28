#!/usr/bin/env python3
"""Fail when stock extension API entry points bypass Tangent policy gateways."""

import ast
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[1]
WIRING_PATH = ROOT / "tangent-chromium/patches/apply-wiring.py"

REQUIRED = {
    "windows.create rejection": ("ShouldRejectWindowCreate(", None),
    "windows.update rejection": ("ShouldRejectWindowUpdate(", None),
    "windows.remove rejection": ("ShouldRejectWindowRemove(", None),
    "tabs.move destination routing": ("MoveWithinLogicalWindow(", None),
    "multi-tab move preflight": ("PreflightLogicalTabMoves(", None),
    "hostless-space enumeration": ("CreateAllWindowValues(", None),
    "hostless tabs.create materialization": ("MaterializeLogicalWindow(", None),
    "favorite duplicate rejection": (
        "ShouldRejectTopologyMutation(",
        "TabListMutation::kDuplicateTab",
    ),
    "favorite pin rejection": (
        "ShouldRejectTopologyMutation(",
        "TabListMutation::kPinTab",
    ),
    "favorite highlight rejection": (
        "ShouldRejectTopologyMutation(",
        "TabListMutation::kHighlightActiveOnly",
    ),
    "favorite move rejection": (
        "ShouldRejectTopologyMutation(",
        "TabListMutation::kMoveTab",
    ),
    "favorite group rejection": (
        "ShouldRejectTopologyMutation(",
        "TabListMutation::kAddTabsToGroup",
    ),
    "favorite ungroup rejection": (
        "ShouldRejectTopologyMutation(",
        "TabListMutation::kUngroup",
    ),
}



def replacement_bodies(source, path):
    try:
        module = ast.parse(source, filename=str(path))
        edits_node = next(
            node.value
            for node in module.body
            if isinstance(node, ast.Assign)
            and any(
                isinstance(target, ast.Name) and target.id == "EDITS"
                for target in node.targets
            )
        )
        edits = ast.literal_eval(edits_node)
    except (StopIteration, SyntaxError, ValueError) as error:
        raise ValueError(f"cannot parse literal EDITS from {path}: {error}") from error

    # The fourth tuple field is only an idempotence sentinel. A gateway name
    # there proves nothing. Return replacement bodies (field 3) only.
    return [
        edit[2] for edit in edits if isinstance(edit, tuple) and len(edit) == 4
    ]


def missing_gateways(replacements):
    missing = []
    for label, (gateway, operation) in REQUIRED.items():
        qualified = f"tangent::TangentExtensionApi::{gateway}"
        if not any(
            qualified in replacement
            and (operation is None or operation in replacement)
            for replacement in replacements
        ):
            missing.append(label)
    return missing


def self_test():
    passing = []
    for gateway, operation in REQUIRED.values():
        body = f"tangent::TangentExtensionApi::{gateway}"
        if operation is not None:
            body += f" tab_id, {operation}, &error"
        passing.append(body)

    missing = missing_gateways(passing)
    if missing:
        print(f"FAIL: passing extension fixture was rejected: {missing}")
        return 1

    without_favorite_guards = [
        replacement
        for replacement in passing
        if "ShouldRejectTopologyMutation" not in replacement
    ]
    missing = missing_gateways(without_favorite_guards)
    favorite_labels = sorted(
        label for label in REQUIRED if label.startswith("favorite ")
    )
    if sorted(missing) != favorite_labels:
        print(
            "FAIL: removing every favorite guard did not reject exactly the "
            f"favorite topology contracts: {missing}"
        )
        return 1

    sentinel_only = [
        (
            "stock.cc",
            "old",
            "stock code without a Tangent call",
            f"tangent::TangentExtensionApi::{gateway}",
        )
        for gateway, _operation in REQUIRED.values()
    ]
    source = f"EDITS = {sentinel_only!r}\n"
    if len(missing_gateways(replacement_bodies(source, "<self-test>"))) != len(
        REQUIRED
    ):
        print("FAIL: idempotence sentinels were mistaken for installed calls")
        return 1

    print(
        "PASS: extension checker accepts a complete fixture and rejects "
        "all-favorite-guard removal plus sentinel-only mutations"
    )
    return 0


if sys.argv[1:] == ["--self-test"]:
    sys.exit(self_test())
if sys.argv[1:]:
    print(f"usage: {Path(sys.argv[0]).name} [--self-test]", file=sys.stderr)
    sys.exit(2)

try:
    replacements = replacement_bodies(WIRING_PATH.read_text(), WIRING_PATH)
except ValueError as error:
    print(f"FAIL: {error}")
    sys.exit(1)

missing = missing_gateways(replacements)
if missing:
    print("FAIL: extension contract wiring is incomplete:")
    for label in missing:
        print(f"  - {label}")
    sys.exit(1)

print(f"PASS: {len(REQUIRED)}/{len(REQUIRED)} extension contract gateways wired")
