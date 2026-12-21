"""Header-free PR check for the native menu handoff. Full builds resolve
declarations and Chromium patch additions with tools/clang/contracts.py.
"""

from pathlib import Path
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[1] / "tangent-chromium/browser"
VIEWS = ROOT / "ui/views"
MENU_CALLS = {"RunMenuAt", "popUpContextMenu", "popUpMenuPositioningItem"}


def tokens(source):
    # Let Clang discard comments and strings. No SDK or Chromium headers.
    result = subprocess.run(["clang", "-cc1", "-x", "objective-c++",
                             "-dump-raw-tokens", "-"], input=source,
                            text=True, capture_output=True, check=True)
    for line in result.stderr.splitlines():
        kind, _, value = line.partition(" '")
        if kind in {"raw_identifier", "l_brace", "r_brace", "arrow", "period", "l_paren", "r_paren"}:
            yield value.partition("'")[0]


def body(words, method):
    # A call can precede its definition. Only accept a parameter list
    # followed by a body, skipping calls, declarations and references.
    for i, word in enumerate(words):
        if word == method and words[i + 1:i + 2] == ["("]:
            start = words.index(")", i + 2) + 1
            if words[start:start + 1] == ["{"]:
                break
    else:
        raise ValueError(f"Missing definition of {method}")
    depth = 1
    for i in range(start + 1, len(words)):
        depth += (words[i] == "{") - (words[i] == "}")
        if not depth:
            return words[start + 1:i]
    raise ValueError(f"Unterminated {method}")


def require_order(words, method, *operations):
    found = [name for name in body(words, method) if name in operations]
    if found != list(operations):
        raise ValueError(f"{method} requires {operations}, got {found}")


def shortcuts(words):
    for i, name in enumerate(words):
        if name in MENU_CALLS:
            yield name
        if name == "OnMouseCaptureLost" and i and words[i - 1] in {"->", "."}:
            yield name


class InputTest(unittest.TestCase):
    def test_single_native_runner(self):
        calls = []
        for path in ROOT.rglob("*"):
            if path.suffix not in {".h", ".cc", ".mm", ".inc"} or "test" in path.relative_to(ROOT).parts:
                continue
            source = path.read_text()
            if any(name in source for name in MENU_CALLS | {"OnMouseCaptureLost"}):
                calls.extend((path, name) for name in shortcuts(list(tokens(source))))
        self.assertEqual(calls, [(VIEWS / "tangent_context_menus.cc", "RunMenuAt")])

    def test_production_handoff(self):
        menus = list(tokens((VIEWS / "tangent_context_menus.cc").read_text()))
        require_order(menus, "RunContextMenu", "PauseContextMenuPointerMac",
                      "PrepareForNativeContextMenu", "RunMenuAt")
        require_order(menus, "FinishTracking", "RunAndReset", "OnNativeContextMenuClosed")
        view = list(tokens((VIEWS / "tangent_browser_view.cc").read_text()))
        prepare = body(view, "PrepareForNativeContextMenu")
        self.assertIn("ReleaseCapture", prepare)
        self.assertNotIn("ForwardMouseEventGpuiMac", prepare)
        bridge = list(tokens((VIEWS / "tangent_browser_view_mac.mm").read_text()))
        require_order(bridge, "HostViewForwardMouse", "trackingContextMenu", "window_handle_mouse")
        # The window's own routes ask one place whether a menu has the pointer.
        self.assertIn("trackingContextMenu", body(bridge, "WindowPointerIsTheSurfaces"))
        for route in ("ForwardMouseEventGpuiMac", "ForwardScrollEventGpuiMac"):
            require_order(bridge, route, "WindowPointerIsTheSurfaces", "window_handle_mouse")
        commands = list(tokens((VIEWS / "tangent_browser_view_commands.cc").read_text()))
        for claim in ("gpui_transient_ui_open_", "gpui_captures_page_pointer_"):
            require_order(commands, "NonClientHitTest", claim, "HTCLIENT", "HTCAPTION")

    def test_broken_handoff(self):
        code = """void Bad() { root->OnMouseCaptureLost(); runner.RunMenuAt();
                               /* trackingContextMenu */ api.window_handle_mouse(); }"""
        words = list(tokens(code))
        self.assertEqual(list(shortcuts(words)), ["OnMouseCaptureLost", "RunMenuAt"])
        with self.assertRaisesRegex(ValueError, "trackingContextMenu"):
            require_order(words, "Bad", "trackingContextMenu", "window_handle_mouse")


if __name__ == "__main__":
    unittest.main()
