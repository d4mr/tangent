#!/usr/bin/env python3
"""Tests for fuzz-tangent.py: app identity, the palette-opened oracle, and
that every line it sends is one the host acts on."""

from pathlib import Path
import importlib.util
import json
import random
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "fuzz_tangent", ROOT / "scripts" / "fuzz-tangent.py")
fuzz = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fuzz)


def gate_line(enabled, palette):
    """frame.rs's gate-flip line, rendered from its own format string."""
    source = (ROOT / "tangent-ui" / "src" / "frame.rs").read_text()
    fmt = re.search(r'"(drag zones gate -> \{\}:[^"]*)"', source, re.S)
    template = re.sub(r"\\\n\s*", "", fmt.group(1))
    values = ["false"] * template.count("{}")
    values[0] = str(enabled).lower()
    names = re.findall(r"(\w+)=\{\}", template)
    values[1 + names.index("palette")] = str(palette).lower()
    return template.replace("{}", "%s") % tuple(values)


class PaletteOracleTest(unittest.TestCase):
    def test_palette_opening_is_seen(self):
        self.assertTrue(fuzz.palette_gate_closed(
            ["noise", gate_line(enabled=False, palette=True)]))

    def test_gate_closed_by_another_term_is_not_the_palette(self):
        self.assertFalse(fuzz.palette_gate_closed(
            [gate_line(enabled=False, palette=False)]))

    def test_no_flip_is_not_an_open(self):
        self.assertFalse(fuzz.palette_gate_closed(
            [gate_line(enabled=True, palette=False)]))

    def test_open_goes_through_new_tab_command(self):
        self.assertEqual(
            fuzz.PALETTE_OPEN,
            'event {"type":"browser_command","command":34014}')


class AppIdentityTest(unittest.TestCase):
    def test_pattern_matches_the_launched_bundle(self):
        launcher = (ROOT / "scripts" / "run-tangent.sh").read_text()
        self.assertIn('APP="$OUT_DIR/Tangent.app/Contents/MacOS/Tangent"',
                      launcher)
        command = ("/Users/me/chromium/src/out/Tangent/Tangent.app/Contents/"
                   "MacOS/Tangent --user-data-dir=/tmp/p --tangent-test-input")
        self.assertRegex(command, fuzz.APP_PATTERN)

    def test_pattern_skips_helpers(self):
        helper = ("/Users/me/chromium/src/out/Tangent/Tangent.app/Contents/"
                  "Frameworks/Tangent Helper (Renderer).app/Contents/MacOS/"
                  "Tangent Helper (Renderer) --type=renderer")
        self.assertNotRegex(helper, fuzz.APP_PATTERN)


HOST = ROOT / "tangent-chromium" / "browser" / "ui"
# TangentBrowserView's definitions span tangent_browser_view*.cc.
VIEW_SOURCES = sorted((HOST / "views").glob("tangent_browser_view*.cc"))


def view_source():
    return "\n".join(path.read_text() for path in VIEW_SOURCES)

# What a handler's parse calls require of the payload. A TabTarget or
# SavedTarget is a nested "target" object (ParseTabTarget / ParseSavedTarget).
TARGET_KEYS = {
    "ParseTabTarget": ("profile_key", "tab_id"),
    "ParseSavedTarget": ("profile_key", "space_id", "saved_id"),
}
FIND_TYPES = {"FindString": str, "FindBool": bool, "FindInt": int,
              "FindDouble": (int, float), "FindList": list, "FindDict": dict}


def method_body(source, method, owner="TangentBrowserView"):
    """The brace-matched body of `owner`::`method`, or None."""
    start = re.search(
        rf"void {owner}::{method}\([^)]*\)\s*{{", source)
    if not start:
        return None
    depth, index = 1, start.end()
    while depth:
        depth += {"{": 1, "}": -1}.get(source[index], 0)
        index += 1
    return source[start.end():index]


def handler_bodies():
    """Host event type -> the body of the handler the host dispatches it to."""
    names = dict(re.findall(
        r'inline constexpr std::string_view (k\w+) = "([^"]+)";',
        (HOST / "tangent_event_names.h").read_text()))
    table = re.findall(
        r"TANGENT_GPUI_EVENT_HANDLER\((k\w+),\s*(\w+)\)",
        (HOST / "views" / "tangent_gpui_event_handlers.inc").read_text())
    source = view_source()
    bodies = {}
    for constant, method in table:
        body = method_body(source, method)
        if body is not None:
            bodies[names[constant]] = body
    return bodies


def harness_verbs():
    """The first words PollTestInput acts on."""
    body = method_body((HOST / "views" / "tangent_test_input.cc").read_text(),
                       "PollTestInput", owner="TangentTestInput")
    return set(re.findall(r'parts\[0\] == "(\w+)"', body))


def contract_problems(payload, body):
    problems = []
    for parser, keys in TARGET_KEYS.items():
        if f"{parser}(event)" in body:
            target = payload.get("target")
            if not isinstance(target, dict):
                problems.append(f"{parser} needs a target object")
                continue
            problems += [f"target.{key} missing" for key in keys
                         if not isinstance(target.get(key), str)]
    for find, kind in FIND_TYPES.items():
        for key in re.findall(rf'event\.{find}\("(\w+)"\)', body):
            if not isinstance(payload.get(key), kind):
                problems.append(f"{key} must be {find[4:].lower()}")
    for key in re.findall(r'ParseInsertAnchor\(event, "(\w+)"\)', body):
        if key not in payload:
            problems.append(f"{key} missing (null appends)")
    return problems


def dump_state():
    """A dump with two spaces, saved rows and a split, so every op can fire."""
    def details(ids, split=""):
        return [{"id": tab, "split_id": split if index < 2 else "",
                 "claimed_viewport": "v1" if index == 0 else ""}
                for index, tab in enumerate(ids)]
    first = ["t1", "t2", "t3"]
    return {
        "visible_browser_count": 1,
        "active_space": "s1",
        "spaces": [
            {"id": "s1", "profile_key": "Default", "tabs": first,
             "active_tab": "t1", "tab_details": details(first, "split1"),
             "saved_tabs": [{"saved_id": "r1", "tab_id": "t3",
                             "favorite": False, "loaded": True}]},
            {"id": "s2", "profile_key": "Profile 1", "tabs": ["t4"],
             "active_tab": "t4", "tab_details": details(["t4"]),
             "saved_tabs": []},
        ],
        "viewports": [{"id": "v1", "focused": True, "committed_space": "s1",
                       "presentation": "single",
                       "displayed_tabs": [{"id": "t1"}]}],
    }


class HostContractTest(unittest.TestCase):
    """Every fuzzer line must be one the host acts on. The host
    ignores an unknown event, verb or shape without an error."""

    def test_every_line_reaches_a_handler_in_its_shape(self):
        bodies, verbs = handler_bodies(), harness_verbs()
        self.assertIn("browser_command", bodies)
        self.assertIn("key", verbs)
        seen, problems = set(), []
        for seed in range(400):
            fuzzer = fuzz.Fuzzer(random.Random(seed), dump_state())
            for line in fuzzer.batch(dump_state()):
                verb, _, rest = line.partition(" ")
                if verb != "event":
                    seen.add(verb)
                    if verb not in verbs:
                        problems.append(f"{line!r}: no harness verb {verb!r}")
                    continue
                payload = json.loads(rest)
                kind = payload.get("type")
                seen.add(kind)
                if kind not in bodies:
                    problems.append(f"{line!r}: the host has no {kind!r} event")
                    continue
                problems += [f"{kind}: {problem}" for problem in
                             contract_problems(payload, bodies[kind])]
        self.assertEqual(sorted(set(problems)), [])
        # The test sees every op the fuzzer has, or it proves nothing.
        self.assertLessEqual(
            {"space_selected", "navigate", "tab_selected", "tab_closed",
             "tab_save_requested", "tab_favorite_set", "browser_command",
             "saved_tab_favorite_changed", "split_close", "scroll", "key"},
            seen)


if __name__ == "__main__":
    unittest.main()
