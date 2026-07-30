#!/usr/bin/env python3
"""Fail when stock extension API entry points bypass Tangent policy gateways."""

import ast
from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[1]
WIRING_PATH = ROOT / "tangent-chromium/patches/apply-wiring.py"
WIRING = WIRING_PATH.read_text()

required = {
    "windows.create rejection": "ShouldRejectWindowCreate(",
    "windows.update rejection": "ShouldRejectWindowUpdate(",
    "windows.remove rejection": "ShouldRejectWindowRemove(",
    "tabs.move destination routing": "MoveWithinLogicalWindow(",
    "multi-tab move preflight": "PreflightLogicalTabMoves(",
    "hostless-space enumeration": "CreateAllWindowValues(",
    "hostless tabs.create materialization": "MaterializeLogicalWindow(",
}

try:
    module = ast.parse(WIRING, filename=str(WIRING_PATH))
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
    print(f"FAIL: cannot parse literal EDITS from {WIRING_PATH}: {error}")
    sys.exit(1)

# The fourth tuple field is only an idempotence sentinel. A gateway name there
# proves nothing. Inspect replacement bodies (field 3) and require the actual
# fully-qualified C++ call expression that apply-wiring installs.
replacement_bodies = [
    edit[2] for edit in edits if isinstance(edit, tuple) and len(edit) == 4
]
missing = [
    label
    for label, marker in required.items()
    if not any(
        f"tangent::TangentExtensionApi::{marker}" in replacement
        for replacement in replacement_bodies
    )
]
if missing:
    print("FAIL: extension contract wiring is incomplete:")
    for label in missing:
        print(f"  - {label}")
    sys.exit(1)

print(f"PASS: {len(required)}/{len(required)} extension contract gateways wired")
