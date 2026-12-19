#!/usr/bin/env python3
"""Gate a release build on Tangent's branding being real.

    ./scripts/check-branding.py            # report status, exit 1 if not ready
    ./scripts/check-branding.py --warn     # report, but always exit 0

A dev build may carry placeholder art and unresolved names. A signed,
notarized, publicly downloadable build may not, and the build itself does not
notice them.

This is the one gateway that decides "is the branding shippable", so release
packaging asks here rather than re-deriving the answer.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
BRANDING_DIR = REPO_ROOT / "tangent-chromium" / "branding"
BRANDING_FILE = BRANDING_DIR / "theme" / "tangent" / "BRANDING"
GENERATED = BRANDING_DIR / "theme" / "GENERATED"

# Fields that must be non-empty and sentinel-free before a public build.
# MAC_TEAM_ID is checked separately: it is blank in Chromium's own file and only
# becomes required once we actually sign (docs/releases.md).
REQUIRED = [
    "COMPANY_FULLNAME",
    "COMPANY_SHORTNAME",
    "PRODUCT_FULLNAME",
    "PRODUCT_SHORTNAME",
    "COPYRIGHT",
    "MAC_BUNDLE_ID",
    "MAC_CREATOR_CODE",
]

SENTINEL = "TODO-DECIDE"


def parse_branding(path: Path) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, _, value = line.partition("=")
        fields[key.strip()] = value.strip()
    return fields


def branding_problems(branding_file: Path, require_team_id: bool) -> list[str]:
    if not branding_file.exists():
        return [f"missing {branding_file.name}"]
    problems: list[str] = []
    fields = parse_branding(branding_file)
    for key in REQUIRED:
        value = fields.get(key, "")
        if not value:
            problems.append(f"BRANDING: {key} is empty")
        elif SENTINEL in value:
            problems.append(f"BRANDING: {key} still carries a {SENTINEL} sentinel")
    if require_team_id and not fields.get("MAC_TEAM_ID"):
        problems.append(
            "BRANDING: MAC_TEAM_ID is empty (needs the Apple Developer team)")
    return problems


def dev_branding_problems(branding_file: Path, dev_file: Path) -> list[str]:
    """BRANDING.dev is what a dev build is compiled with
    (scripts/build-chromium.sh). It may differ from BRANDING in one field: its
    bundle ID is the release one followed by .dev, which is the ending the
    updater refuses (tangent_update_policy.cc). Anything else that differed
    would make the dev build a different product from the one that ships."""
    if not branding_file.exists() or not dev_file.exists():
        return [f"missing {dev_file.name}"] if not dev_file.exists() else []
    release = parse_branding(branding_file)
    dev = parse_branding(dev_file)
    problems: list[str] = []
    for key in sorted(set(release) | set(dev)):
        if key == "MAC_BUNDLE_ID":
            continue
        if release.get(key) != dev.get(key):
            problems.append(
                f"{dev_file.name}: {key} differs from {branding_file.name}")
    expected = release.get("MAC_BUNDLE_ID", "") + ".dev"
    if dev.get("MAC_BUNDLE_ID") != expected:
        problems.append(
            f"{dev_file.name}: MAC_BUNDLE_ID must be {expected}, "
            f"found {dev.get('MAC_BUNDLE_ID')!r}")
    return problems


def placeholder_problems(generated: Path) -> list[str]:
    if not generated.exists():
        return ["branding assets have never been generated "
                "(run ./scripts/make-icons.py)"]
    if "placeholder: yes" in generated.read_text():
        return ["branding assets are PLACEHOLDERS "
                "(rerun ./scripts/make-icons.py with real artwork)"]
    return []


def asset_problems(verify: subprocess.CompletedProcess[str]) -> list[str]:
    """Turn make-icons.py --verify into problems.

    Asset completeness is make-icons.py's authority, so its EXIT CODE is the
    verdict and its stdout only enriches the message. A verifier that dies
    prints no " M " line, so its output alone would read as "nothing missing".
    """
    if verify.returncode == 0:
        return []
    missing = [line[3:].strip() for line in verify.stdout.splitlines()
               if line.startswith(" M ")]
    if missing:
        return [f"missing asset: {name}" for name in missing]
    detail = (verify.stderr.strip() or verify.stdout.strip() or "no output")
    return [f"asset verifier exited {verify.returncode} without naming a "
            f"missing file: {detail.splitlines()[-1]}"]


def self_test() -> int:
    """Prove each rule above can fail. A gate nobody has watched fail is not a
    gate. Run this whenever the checks or make-icons.py's output changes."""
    import tempfile

    def result(code: int, out: str = "", err: str = ""):
        return subprocess.CompletedProcess(args=[], returncode=code,
                                           stdout=out, stderr=err)

    failures: list[str] = []

    def expect(label: str, problems: list[str], should_fire: bool):
        if bool(problems) != should_fire:
            failures.append(
                f"{label}: expected {'a problem' if should_fire else 'clean'}, "
                f"got {problems or 'clean'}")

    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        clean = "\n".join(f"{k}=Real Value" for k in REQUIRED)

        good = root / "BRANDING"
        good.write_text(clean + "\nMAC_TEAM_ID=ABCDE12345\n")
        expect("clean BRANDING", branding_problems(good, False), False)
        expect("clean BRANDING with team id",
               branding_problems(good, True), False)

        empty = root / "BRANDING.empty"
        empty.write_text(clean.replace("COPYRIGHT=Real Value", "COPYRIGHT="))
        expect("empty COPYRIGHT", branding_problems(empty, False), True)

        sentinel = root / "BRANDING.sentinel"
        sentinel.write_text(
            clean.replace("COMPANY_FULLNAME=Real Value",
                          f"COMPANY_FULLNAME={SENTINEL}-COMPANY"))
        expect("sentinel COMPANY_FULLNAME",
               branding_problems(sentinel, False), True)

        no_team = root / "BRANDING.noteam"
        no_team.write_text(clean + "\nMAC_TEAM_ID=\n")
        expect("missing MAC_TEAM_ID when required",
               branding_problems(no_team, True), True)
        expect("missing MAC_TEAM_ID when not required",
               branding_problems(no_team, False), False)

        expect("absent BRANDING", branding_problems(root / "nope", False), True)

        release = root / "BRANDING.release"
        release.write_text(clean + "\nMAC_TEAM_ID=ABCDE12345\n")
        release_id = parse_branding(release)["MAC_BUNDLE_ID"]
        dev = root / "BRANDING.dev"
        dev.write_text(release.read_text().replace(
            f"MAC_BUNDLE_ID={release_id}", f"MAC_BUNDLE_ID={release_id}.dev"))
        expect("dev branding in step", dev_branding_problems(release, dev), False)
        dev.write_text(release.read_text())
        expect("dev branding with the release bundle ID",
               dev_branding_problems(release, dev), True)
        dev.write_text(release.read_text().replace(
            f"MAC_BUNDLE_ID={release_id}", f"MAC_BUNDLE_ID={release_id}.nightly"))
        expect("dev branding with another channel's bundle ID",
               dev_branding_problems(release, dev), True)
        dev.write_text(release.read_text().replace(
            f"MAC_BUNDLE_ID={release_id}", f"MAC_BUNDLE_ID={release_id}.dev"
        ).replace("PRODUCT_FULLNAME=Real Value", "PRODUCT_FULLNAME=Other"))
        expect("dev branding with another product name",
               dev_branding_problems(release, dev), True)
        dev.write_text(release.read_text().replace(
            f"MAC_BUNDLE_ID={release_id}", f"MAC_BUNDLE_ID={release_id}.dev"
        ).replace("MAC_TEAM_ID=ABCDE12345\n", ""))
        expect("dev branding without a field the release has",
               dev_branding_problems(release, dev), True)
        expect("absent dev branding",
               dev_branding_problems(release, root / "nope.dev"), True)

        generated = root / "GENERATED"
        generated.write_text("placeholder: no\n")
        expect("real artwork", placeholder_problems(generated), False)
        generated.write_text("placeholder: yes\n")
        expect("placeholder artwork", placeholder_problems(generated), True)
        expect("never generated", placeholder_problems(root / "nope"), True)

    expect("verifier success", asset_problems(result(0, " " * 3 + "all good")),
           False)
    expect("verifier names a missing file",
           asset_problems(result(1, " M theme/tangent/app.icns\n")), True)
    # The regression this self-test exists for: a verifier that fails without
    # printing a missing-file line must still take the gate down.
    broken = asset_problems(
        result(1, "", "ModuleNotFoundError: No module named 'PIL'"))
    expect("verifier died without naming a file", broken, True)
    if broken and "PIL" not in broken[0]:
        failures.append(f"broken-verifier problem lost its cause: {broken[0]}")
    expect("verifier failed silently", asset_problems(result(2)), True)

    if failures:
        print("SELF-TEST FAILED:", file=sys.stderr)
        for f in failures:
            print(f"  - {f}", file=sys.stderr)
        return 1
    print("check-branding self-test: every rule fires on purpose.")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--warn", action="store_true",
                    help="report problems but exit 0 (for dev builds)")
    ap.add_argument("--require-team-id", action="store_true",
                    help="also require MAC_TEAM_ID (needed to sign)")
    ap.add_argument("--self-test", action="store_true",
                    help="prove every check in here can fail")
    args = ap.parse_args()

    if args.self_test:
        return self_test()

    problems = branding_problems(BRANDING_FILE, args.require_team_id)
    problems += dev_branding_problems(
        BRANDING_FILE, BRANDING_FILE.with_name("BRANDING.dev"))
    problems += placeholder_problems(GENERATED)
    problems += asset_problems(subprocess.run(
        [sys.executable, str(REPO_ROOT / "scripts" / "make-icons.py"), "--verify"],
        capture_output=True, text=True,
    ))

    if not problems:
        print("Branding is release-ready.")
        return 0

    label = "WARNING" if args.warn else "ERROR"
    print(f"{label}: branding is not release-ready:", file=sys.stderr)
    for p in problems:
        print(f"  - {p}", file=sys.stderr)
    print("\nSee docs/releases.md.", file=sys.stderr)
    return 0 if args.warn else 1


if __name__ == "__main__":
    sys.exit(main())
