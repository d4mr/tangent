#!/usr/bin/env python3
"""Validate the browser registry and require fresh results for every parameter."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BROWSER = ROOT / "tangent-chromium/browser"
UI = ROOT / "tangent-ui/src"
REGISTRY = BROWSER / "test/rare_states.inc"
PREFIX = "Tangent/TangentRareStateTest.Controls/"
APPEARANCES = ("Dark", "Light")
# Existing gaps are named in the registry. An added enum member needs a
# live STATE entry. Deleting a variant also removes its stale obligation.
FAMILIES = {
    "SurfaceFacts": "surfaces.rs",
    "InstallPhase": "surfaces.rs",
    "PermissionKind": "surfaces.rs",
    "SignInState": "surfaces.rs",
    "AlertPhase": "extension_refusals.rs",
    "OnboardingBeat": "onboarding/mod.rs",
    "ImportRunState": "onboarding/mod.rs",
    "DiscoveryState": "onboarding/mod.rs",
    "AccessState": "onboarding/mod.rs",
    "Page": "onboarding/transfer.rs",
    "DownloadState": "state.rs",
    "Stage": "frame/translation.rs",
    "SpaceDraftState": "frame/space_ftux.rs",
    "ProfileCreationState": "frame/space_ftux.rs",
}


def same(what, actual, expected):
    if actual != expected:
        raise ValueError(f"{what}: missing {sorted(expected - actual)}, "
                         f"unexpected {sorted(actual - expected)}")


def variants(source, name):
    body = re.search(rf"enum (?:class )?{name}\s*\{{(.*?)^\}}", source, re.M | re.S)
    if not body:
        raise ValueError(f"missing production enum {name}")
    # Split only at top-level commas. Payloads can contain other types,
    # nested structs, or generics. Comments and attributes are not variants.
    members = re.sub(r"//[^\n]*|/\*.*?\*/|#\[[^]]*\]", "", body[1], flags=re.S)
    while True:
        flat = re.sub(r"\([^()]*\)|\{[^{}]*\}|<[^<>]*>", "", members)
        if flat == members:
            break
        members = flat
    return {entry.strip().split()[0] for entry in members.split(",") if entry.strip()}


def check_crash_copy(source):
    # Static text can be drawn without an AX name. The crash metadata
    # stays available to the owner, but never belongs on the card.
    if re.search(r"\.\s*error_code\b", source):
        raise ValueError("raw crash error_code in the prompt renderer")


def check_welcome_focus(panel, bridge, sheet):
    # The renderer moves to a different key window. Activation messages
    # from the ordered-out widget cannot supply the panel's focus.
    activity = panel.split("- (void)welcomeActivityChanged:", 1)[-1].split("\n}", 1)[0]
    activation = bridge.split("void WindowSetActiveGpuiMac(", 1)[-1].split("\n}", 1)[0]
    if ("WindowSetActiveGpuiMac(" not in activity or
            "welcomePanel" not in activation or "panel.isKeyWindow" not in activation):
        raise ValueError("welcome focus must follow the panel hosting the renderer")
    # A stock checkbox can accept first responder but still miss Tab in a
    # borderless panel. The cookie choice shares the buttons' key-view rule.
    control = sheet.split("@implementation TangentAccountControl", 1)[-1].split("@end", 1)[0]
    check = sheet.split("- (NSButton*)check:", 1)[-1].split("\n}", 1)[0]
    if ("canBecomeKeyView" not in control or "TangentAccountControl alloc" not in check):
        raise ValueError("welcome cookie choice must participate in Tab navigation")


def check_producers(sources):
    # Only UI declarations. Exclude gesture lifecycles and rendering material.
    # Key exclusions by file too, so a new Surface in another view cannot hide
    # behind an existing name.
    known = {(file, family) for family, file in FAMILIES.items()} | {
        ("state.rs", "UpdatePhase"), ("ui_types.rs", "TouchPhase"),
        ("frame/swipe.rs", "SwipePhase"), ("frame.rs", "PageCardSurface"),
        ("state.rs", "SpaceSlideSurface"),
    }
    pattern = re.compile(r"^(?:pub(?:\([^)]+\))?\s+)?enum\s+"
                         r"(\w*(?:Phase|Notice|Prompt|Beat|Alert|Error|Surface|Status|Stage|State)|Page)\b",
                         re.M)
    for path, source in sources:
        for family in pattern.findall(source):
            if (path, family) not in known:
                raise ValueError(f"unregistered UI state enum {family} in {path}")


def registry(text, state_source):
    groups, pictures, phases, effects = set(), set(), set(), set()
    pending = set()
    populated = True
    for line in text.splitlines():
        if line.startswith("// Pending "):
            family, members = line.removeprefix("// Pending ").split(": ")
            if family not in FAMILIES:
                raise ValueError(f"unknown pending family: {family}")
            pending.update(f"{family}.{member}" for member in members.split())
            continue
        if not line or line.startswith("//"):
            continue
        group = re.fullmatch(r"JOURNEY\((\w+)\)", line)
        if group:
            if not populated or group[1] in groups:
                raise ValueError(f"empty or duplicate journey before or at {line}")
            groups.add(group[1])
            populated = False
            continue
        state = re.fullmatch(r'STATE\("([.\w-]+)", (\w+), (\w+), '
                             r'(&TangentRareStateTest::\w+(?:, &TangentRareStateTest::\w+)*)\)', line)
        if not state or not groups or state[2] in pictures:
            raise ValueError(f"invalid or duplicate rare state, setup or effect: {line}")
        phases.add(state[1])
        pictures.add(state[2])
        effects.update(re.findall(r"::(\w+)", state[4]))
        populated = True
    if not populated or not pictures:
        raise ValueError("empty rare state registry or journey")

    ffi = dict(re.findall(r'"([\w-]+)" => UpdatePhase::(\w+)', (UI / "lib.rs").read_text()))
    same("UpdatePhase wire mapping", set(ffi.values()), variants(state_source, "UpdatePhase"))
    policy = (BROWSER / "update/tangent_update_policy.h").read_text()
    names = (BROWSER / "update/tangent_update_policy.cc").read_text()
    wire = dict(re.findall(r'case Phase::(\w+):\s*return "([\w-]+)";', names))
    same("updater phase names", set(wire), variants(policy, "Phase"))
    same("update phases", set(wire.values()) | {"installed"}, set(ffi))
    families = {f"{family}.{v}" for family, path in FAMILIES.items()
                for v in variants((UI / path).read_text(), family)}
    # Singleton states without a backing enum.
    singletons = {"Account.Welcome", "Account.Password", "Account.SigningIn", "Account.Refused",
                  "Account.Unavailable", "Hint.Favorites",
                  "Media.Playing", "Media.Muted", "Media.Paused"}
    singletons.update({"FairPlay.Remember", "FairPlay.Dismiss", "FairPlay.Private",
                       "FairPlay.Insecure", "FairPlay.Peek"})
    required_media = {"PlayWebKit", "AlwaysWebKit", "CloseFairPlay", "ClosePeekNotice"}
    if required_media - effects:
        raise ValueError(f"FairPlay lacks {sorted(required_media - effects)}")
    same("rare states", phases | pending, set(ffi) | families | singletons)
    address_effects = {"AcceptAddress", "AcceptAddressUpdate", "DeclineAddress", "CloseAddress"}
    if address_effects - effects:
        raise ValueError(f"Address card lacks {sorted(address_effects - effects)}")
    if phases & pending:
        raise ValueError(f"registered and pending: {sorted(phases & pending)}")

    # Couple the action list to the actual keyed controls. A new control
    # cannot silently inherit coverage from a different one in its phase.
    update = (UI / "frame/secant_sidebar/update.rs").read_text().split("#[cfg(test)]")[0]
    keys = set(re.findall(r'\.key\("(update-[\w-]+)"\)', update))
    controls = {
        "update-notes": {"OpenNotes"}, "update-heading": {"Expand"},
        "update-dismiss": {"Acknowledge", "Dismiss"},
        "update-automatic": {"EnableAuto", "DisableAuto", "DisabledAuto"},
        "update-action": {"Download", "Restart", "DisabledDownload"},
        "update-retry": {"RetryQuit"},
    }
    same("update controls", keys - {"update-card", "update-action-label"}, set(controls))
    for key, required in controls.items():
        if required - effects:
            raise ValueError(f"{key} lacks {sorted(required - effects)}")
    welcome = (UI / "frame/secant_onboarding.rs").read_text()
    offer = welcome.split("if model.beat == Beat::Sync {")[1].split("if model.beat == Beat::Tone {")[0]
    choices = set(re.findall(r'button\("(onboarding-[\w-]+)"', offer))
    same("onboarding sync choices", choices, {"onboarding-next", "onboarding-account"})
    required = {"SyncOpen", "SyncNotNow", "SyncSkip", "SyncBackAndForward",
                "SyncSound", "SyncPassword", "SubmitPassword", "RefusePassword", "CloseSync"}
    if required - effects:
        raise ValueError(f"onboarding sync lacks {sorted(required - effects)}")
    return ({PREFIX + g + a for g in groups for a in APPEARANCES},
            {f"{a}-{p}.png" for p in pictures for a in APPEARANCES})


def verify(summary, directory, tests, pictures):
    runs = json.loads(summary.read_text())["per_iteration_data"]
    if len(runs) != 1:
        raise ValueError("expected one rare state run")
    # Chromium folds a failed PRE_ into its paired result.
    actual = {n for n in runs[0] if ".PRE_" not in n}
    same("rare browser results", actual, tests)
    for name, records in runs[0].items():
        if [r["status"] for r in records] != ["SUCCESS"]:
            raise ValueError(f"missing or unsuccessful rare state test: {name}")
    same("rare pictures", {p.name for p in directory.glob("*.png") if p.stat().st_size},
         pictures)


def jobs():
    # Eight on a Mac with 12 cores, four on one with fewer.
    return 8 if (os.cpu_count() or 0) >= 12 else 4


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--snapshot", type=Path)
    parser.add_argument("--verify", nargs=2, type=Path, metavar=("SUMMARY", "PICTURES"))
    args = parser.parse_args()
    check_crash_copy((UI / "frame/secant_surfaces.rs").read_text())
    views = BROWSER / "ui/views"
    check_welcome_focus((views / "tangent_browser_view_mac.mm").read_text(),
                        (views / "tangent_browser_view_mac_window.mm").read_text(),
                        (BROWSER / "sync/tangent_account_sheet_mac.inc").read_text())
    files = [*UI.glob("*.rs"), *(UI / "frame").rglob("*.rs"), *(UI / "onboarding").rglob("*.rs")]
    check_producers((str(path.relative_to(UI)), path.read_text()) for path in files)
    tests, pictures = registry(REGISTRY.read_text(), (UI / "state.rs").read_text())
    if args.verify:
        verify(*args.verify, tests, pictures)
    if args.snapshot:
        start = time.monotonic()
        snapshot = Path(subprocess.check_output([
            sys.executable, ROOT / "scripts/lib/build_snapshot.py", "resolve",
            "--checkout", ROOT, args.snapshot], text=True).strip())
        directory = Path(tempfile.mkdtemp(prefix="rare-", dir=snapshot))
        summary = directory / "results.json"
        print(f"Rare state evidence in {directory}", flush=True)
        subprocess.run([ROOT / "scripts/test-browser.sh", args.snapshot,
                        # Each job has its own browser, profile and window, and mostly
                        # waits. A journey takes up to 50 seconds with eight at once,
                        # more than the launcher's own limit.
                        f"--gtest_filter={PREFIX}*", f"--test-launcher-jobs={jobs()}",
                        "--test-launcher-timeout=120000",
                        "--test-launcher-retry-limit=0", f"--test-launcher-summary-output={summary}"],
                       check=True, env=dict(os.environ, TANGENT_TEST_DISPLAY="offscreen",
                                            TANGENT_RARE_CAPTURE=str(directory)))
        verify(summary, directory, tests, pictures)
        print(f"Rare state gate took {time.monotonic() - start:.1f}s")
    print(f"Registered {len(tests)} rare browser pairs and {len(pictures)} pictures")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
