#!/usr/bin/env python3
"""Vendor the DevTools protocol shape the agent endpoint classifies.

The agent endpoint (docs/agent-endpoint.md) classifies every CDP command
and scrubs every event that can carry a credential. Its tests walk the whole
protocol and fail on anything unclassified, so they need the protocol of the
PINNED Chromium, not a hand-written list. This script parses the tree's PDL
files with Chromium's own parser (third_party/inspector_protocol/pdl.py) and
writes a compact JSON (no descriptions) to
tangent-ui/src/agent/cdp_protocol.json.

  scripts/vendor-cdp-protocol.py            # regenerate from the shared tree
  scripts/vendor-cdp-protocol.py --check    # fail if the vendored copy drifted

--check is wired into repin-chromium.sh's post-repin gate and test-all.sh, so a
Chromium roll that adds a command fails until the command is classified.
"""

import argparse
import hashlib
import importlib.util
import json
import os
import sys
from pathlib import Path

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(ROOT, "scripts", "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402

DEFAULT_SRC = str(shared_chromium_dir(Path(ROOT)) / "src")
OUT = os.path.join(ROOT, "tangent-ui", "src", "agent", "cdp_protocol.json")
INPUTS = (
    "third_party/blink/public/devtools_protocol/browser_protocol.pdl",
    "v8/include/js_protocol.pdl",
)


def load_pdl_module(src):
    path = os.path.join(src, "third_party", "inspector_protocol", "pdl.py")
    spec = importlib.util.spec_from_file_location("tangent_vendored_pdl", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def shape(item):
    """Keep only what reachability needs: the name and the type edge."""
    out = {"name": item["name"]}
    if "$ref" in item:
        out["ref"] = item["$ref"]
    elif item.get("type") == "array":
        items = item.get("items", {})
        out["items"] = items.get("$ref", items.get("type"))
    else:
        out["type"] = item.get("type")
    return out


def compact(domains):
    result = []
    for domain in sorted(domains, key=lambda d: d["domain"]):
        types = []
        for t in domain.get("types", []):
            entry = {"id": t["id"], "type": t.get("type")}
            if t.get("type") == "array":
                items = t.get("items", {})
                entry["items"] = items.get("$ref", items.get("type"))
            if "properties" in t:
                entry["properties"] = [shape(p) for p in t["properties"]]
            types.append(entry)
        result.append({
            "domain": domain["domain"],
            "commands": [
                {"name": c["name"],
                 "returns": [shape(r) for r in c.get("returns", [])]}
                for c in sorted(domain.get("commands", []),
                                key=lambda c: c["name"])
            ],
            "events": [
                {"name": e["name"],
                 "params": [shape(p) for p in e.get("parameters", [])]}
                for e in sorted(domain.get("events", []),
                                key=lambda e: e["name"])
            ],
            "types": sorted(types, key=lambda t: t["id"]),
        })
    return result


def render(src):
    pdl = load_pdl_module(src)
    digest = hashlib.sha256()
    domains = []
    for relative in INPUTS:
        path = os.path.join(src, relative)
        sources = set()
        with open(path) as f:
            parsed = pdl.loads(f.read(), path, False, sources)
        for source in sorted(sources):
            with open(source, "rb") as f:
                digest.update(os.path.relpath(source, src).encode())
                digest.update(f.read())
        domains.extend(parsed["domains"])
    body = compact(domains)
    lines = ['{"source_sha256": "%s",' % digest.hexdigest(), '"domains": [']
    lines.append(",\n".join(json.dumps(d, sort_keys=True) for d in body))
    lines.append("]}")
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--chromium-src", default=DEFAULT_SRC)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    for relative in INPUTS:
        if not os.path.isfile(os.path.join(args.chromium_src, relative)):
            print("ERROR: %s not found under %s" % (relative, args.chromium_src),
                  file=sys.stderr)
            return 2
    rendered = render(args.chromium_src)
    if args.check:
        try:
            with open(OUT) as f:
                current = f.read()
        except FileNotFoundError:
            current = ""
        if current != rendered:
            print("FAIL: %s is stale against %s; run "
                  "scripts/vendor-cdp-protocol.py and classify what changed"
                  % (os.path.relpath(OUT, ROOT), args.chromium_src),
                  file=sys.stderr)
            return 1
        print("PASS: vendored CDP protocol matches the pinned tree")
        return 0
    with open(OUT, "w") as f:
        f.write(rendered)
    print("wrote %s" % os.path.relpath(OUT, ROOT))
    return 0


if __name__ == "__main__":
    sys.exit(main())
