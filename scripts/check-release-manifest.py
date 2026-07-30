#!/usr/bin/env python3
"""Validate a Tangent release manifest (docs/production-build.md W7).

The manifest is the authority for what a channel is serving; every update
mechanism projects from it. So the gate that decides whether a manifest may be
published has to check more than JSON Schema can express -- schema validation
proves the shape, and every interesting way to break a release is well-shaped.

The cross-field rules below are the ones that turn into a silent, fleet-wide
failure rather than an error anyone sees:

  * `minimum` above `current` strands every install: they are told they are
    unsupported and simultaneously offered nothing newer to move to.
  * A `current` that is not ahead of what shipped makes the updater refuse the
    update on every machine, with no error surfaced anywhere.
  * A halted manifest with no reason is a 3am mystery.
  * A rollout of 0 is almost always a mistake for a published manifest -- it
    reads as "released" while reaching nobody.
  * A duplicate arch means which build a client gets depends on list order.

Deliberately NOT checked here: that the artifact URLs resolve and their hashes
match. This script gates a LOCAL CANDIDATE'S shape and internal consistency so
it can run offline in CI. A successful result is not publication evidence; the
repository has no artifact uploader or manifest-KV writer.

Usage:
  check-release-manifest.py release/manifest.stable.json --shipped 0.1.0
  check-release-manifest.py --self-test
"""

import argparse
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
SCHEMA_PATH = REPO_ROOT / "release" / "manifest.schema.json"
SCHEMA_VALIDATOR = (
    REPO_ROOT / "scripts" / "validate-release-manifest-schema.mjs"
)
VERSION_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
SHA256_RE = re.compile(r"^[a-f0-9]{64}$")
CHANNELS = {"stable", "beta", "dev"}
ARCHES = {"arm64", "x86_64", "universal"}


def triple(text):
    match = VERSION_RE.match(text or "")
    return tuple(int(part) for part in match.groups()) if match else None


def schema_problems(manifest):
    """Validate shape through the same implementation used by the Worker."""
    result = subprocess.run(
        ["node", str(SCHEMA_VALIDATOR), str(SCHEMA_PATH)],
        input=json.dumps(manifest),
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode not in (0, 1):
        detail = result.stderr.strip() or f"exit status {result.returncode}"
        raise RuntimeError(f"manifest schema validator failed: {detail}")
    problems = json.loads(result.stdout)
    if not isinstance(problems, list) or not all(
            isinstance(problem, str) for problem in problems):
        raise RuntimeError("manifest schema validator returned a bad receipt")
    return problems


def validate(manifest, shipped):
    """Return candidate problems. Empty means internally valid, not published."""
    problems = schema_problems(manifest)
    if problems:
        return problems

    def require(cond, message):
        if not cond:
            problems.append(message)

    require(manifest.get("schema_version") == 1,
            f"schema_version must be 1, got {manifest.get('schema_version')!r}")
    require(manifest.get("channel") in CHANNELS,
            f"channel must be one of {sorted(CHANNELS)}, got "
            f"{manifest.get('channel')!r}")
    require(bool(manifest.get("generated_at")), "generated_at is required")

    current = triple(manifest.get("current"))
    require(current is not None,
            f"current must be MAJOR.MINOR.PATCH, got {manifest.get('current')!r}")

    if "minimum" in manifest:
        minimum = triple(manifest["minimum"])
        require(minimum is not None,
                f"minimum must be MAJOR.MINOR.PATCH, got {manifest['minimum']!r}")
        if minimum and current and minimum > current:
            problems.append(
                f"minimum {manifest['minimum']} is ABOVE current "
                f"{manifest['current']}: every install would be told it is "
                f"unsupported with nothing newer to move to")

    require(shipped is not None,
            "last shipped version is required; monotonicity cannot be inferred")
    if shipped is not None and current is not None and current <= shipped:
        problems.append(
            f"current {manifest['current']} is not ahead of the last shipped "
            f"version {'.'.join(str(p) for p in shipped)}: the updater would "
            f"refuse this on every installed copy, silently")

    if manifest.get("halted") and not manifest.get("halted_reason"):
        problems.append(
            "halted is true with no halted_reason: whoever finds this at 3am "
            "needs to know why it was stopped")

    rollout = manifest.get("rollout")
    if rollout is not None:
        fraction = rollout.get("fraction")
        require(isinstance(fraction, (int, float)) and 0 <= fraction <= 1,
                f"rollout.fraction must be 0..1, got {fraction!r}")
        require(isinstance(rollout.get("salt"), str)
                and len(rollout.get("salt", "")) >= 8,
                "rollout.salt must be at least 8 characters; it is what makes "
                "eligibility deterministic per install rather than a coin flip")
        if fraction == 0:
            problems.append(
                "rollout.fraction is 0: the manifest reads as released while "
                "reaching nobody. Use halted for an intentional stop")

    artifacts = manifest.get("artifacts")
    if not isinstance(artifacts, list) or not artifacts:
        problems.append("artifacts must be a non-empty list")
    else:
        seen = set()
        for index, artifact in enumerate(artifacts):
            where = f"artifacts[{index}]"
            arch = artifact.get("arch")
            require(arch in ARCHES,
                    f"{where}.arch must be one of {sorted(ARCHES)}, got {arch!r}")
            if arch in seen:
                problems.append(
                    f"{where}: duplicate arch {arch!r} -- which build a client "
                    f"receives would depend on list order")
            seen.add(arch)
            require(isinstance(artifact.get("url"), str)
                    and artifact.get("url", "").startswith(("https://", "http://")),
                    f"{where}.url must be an absolute URL")
            require(isinstance(artifact.get("size"), int)
                    and artifact.get("size", 0) > 0,
                    f"{where}.size must be a positive integer")
            require(bool(SHA256_RE.match(artifact.get("sha256", ""))),
                    f"{where}.sha256 must be 64 lowercase hex characters")

    return problems


def self_test():
    """Every rule above must actually reject the thing it describes. A
    validator whose rules cannot fire is the same defect it exists to prevent."""
    good = {
        "schema_version": 1,
        "channel": "stable",
        "generated_at": "2026-07-29T00:00:00Z",
        "current": "0.2.0",
        "artifacts": [{
            "arch": "arm64",
            "url": "https://updates.tangent.place/0.2.0/Tangent-arm64.dmg",
            "size": 180000000,
            "sha256": "a" * 64,
        }],
    }
    cases = [
        ("baseline candidate is valid", good, (0, 1, 0), 0),
        ("minimum above current",
         {**good, "minimum": "0.3.0"}, (0, 1, 0), 1),
        ("current not ahead of shipped", good, (0, 2, 0), 1),
        ("missing shipped authority", good, None, 1),
        ("halted without a reason", {**good, "halted": True}, (0, 1, 0), 1),
        ("rollout of zero",
         {**good, "rollout": {"fraction": 0, "salt": "abcdefgh"}},
         (0, 1, 0), 1),
        ("short salt",
         {**good, "rollout": {"fraction": 0.5, "salt": "abc"}},
         (0, 1, 0), 1),
        ("duplicate arch",
         {**good, "artifacts": good["artifacts"] * 2}, (0, 1, 0), 1),
        ("bad hash",
         {**good, "artifacts": [{**good["artifacts"][0], "sha256": "nope"}]},
         (0, 1, 0), 1),
        ("wrong schema version", {**good, "schema_version": 2}, (0, 1, 0), 1),
        ("schema rejects unknown properties",
         {**good, "surprise": True}, (0, 1, 0), 1),
        ("schema enforces date-time format",
         {**good, "generated_at": "eventually"}, (0, 1, 0), 1),
    ]
    failures = 0
    for name, manifest, shipped, expected in cases:
        problems = validate(manifest, shipped)
        if len(problems) != expected:
            print(f"FAIL: {name}: expected {expected} problem(s), got "
                  f"{len(problems)}: {problems}", file=sys.stderr)
            failures += 1
    if failures:
        return 1

    with tempfile.TemporaryDirectory(
            prefix="tangent-manifest-self-test.") as raw:
        path = Path(raw) / "manifest.json"
        path.write_text(json.dumps(good), encoding="utf-8")
        gateway_cases = [
            ("CLI rejects missing shipped authority", [], 2),
            ("CLI accepts an increasing candidate",
             ["--shipped", "0.1.0"], 0),
            ("CLI rejects an unchanged candidate",
             ["--shipped", "0.2.0"], 1),
        ]
        for name, extra, expected in gateway_cases:
            result = subprocess.run(
                [sys.executable, str(Path(__file__).resolve()), str(path), *extra],
                capture_output=True,
                text=True,
                check=False,
            )
            if result.returncode != expected:
                print(
                    f"FAIL: {name}: expected exit {expected}, got "
                    f"{result.returncode}: {result.stdout}{result.stderr}",
                    file=sys.stderr,
                )
                failures += 1
    if failures:
        return 1
    print(
        f"OK: {len(cases)} manifest rules and {len(gateway_cases)} CLI "
        "gateway fixtures each fire exactly when they should"
    )
    return 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("manifest", nargs="?", type=Path)
    parser.add_argument(
        "--shipped",
        help="last version served by this channel's authoritative manifest",
    )
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args()

    if args.self_test:
        return self_test()
    if not args.manifest:
        parser.error("a manifest path is required (or --self-test)")
    if not args.shipped:
        parser.error(
            "--shipped is required; monotonicity cannot be inferred from a "
            "candidate manifest"
        )

    manifest = json.loads(args.manifest.read_text())
    shipped = triple(args.shipped)
    if shipped is None:
        parser.error("--shipped must be MAJOR.MINOR.PATCH")
    problems = validate(manifest, shipped)
    if problems:
        print(f"ERROR: {args.manifest} is not a valid candidate:", file=sys.stderr)
        for problem in problems:
            print(f"  - {problem}", file=sys.stderr)
        return 1
    print(f"OK: {args.manifest} is an internally valid candidate "
          f"({manifest['channel']} {manifest['current']}; not published)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
