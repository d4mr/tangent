#!/usr/bin/env python3
"""Fail when stock extension API entry points bypass Tangent policy gateways."""

from pathlib import Path
import sys


ROOT = Path(__file__).resolve().parents[1]
WIRING = (ROOT / "tangent-chromium/patches/apply-wiring.py").read_text()
ADAPTER = (
    ROOT / "tangent-chromium/browser/extensions/extension_api_adapter.cc"
).read_text()

required = {
    "windows.create rejection": "ShouldRejectWindowCreate",
    "windows.update rejection": "ShouldRejectWindowUpdate",
    "tabs.move destination routing": "requested_window_id",
    "multi-tab move preflight": "PreflightLogicalTabMoves",
    "hostless-space enumeration": "CatalogSnapshot().spaces",
    "hostless tabs.create materialization": "MaterializeLogicalWindow",
}

missing = [
    label
    for label, marker in required.items()
    if marker not in WIRING and marker not in ADAPTER
]
if missing:
    print("FAIL: extension contract wiring is incomplete:")
    for label in missing:
        print(f"  - {label}")
    sys.exit(1)

print(f"PASS: {len(required)}/{len(required)} extension contract gateways wired")
