#!/usr/bin/env python3
"""Fail when extension code can reach a hidden Tangent host around its gateway.

Two halves, both of which must hold (docs/extension-model.md section 4):

1. Structural contracts. Each Tangent interception is a hunk in
   tangent-chromium/patches/apply-wiring.py. A contract names the stock file
   the hunk patches and the calls the hunk must ADD there (replacement minus
   anchor, so a later hunk that merely re-quotes an earlier one proves
   nothing, and an idempotence sentinel is never read). Deleting any
   interception turns this red.

2. Inventory. TangentTabListGateway sees every mutation made through
   TabListInterface. Extension code can still reach a Browser another way:
   Navigate(), GetTabStripModel(), chrome:: tab commands, or a downcast of a
   tab list. Every such call site in STOCK Chromium (the checkout's HEAD, so
   an upstream bump re-runs the audit) must be classified below, either as a
   site some contract intercepts, or with the reason it cannot mutate a hidden
   host. A new, moved or removed site turns this red until it is classified.

Usage: check-extension-contract-wiring.py [--chromium-src PATH]
       check-extension-contract-wiring.py --wiring PATH [--chromium-src PATH]
       check-extension-contract-wiring.py --self-test
"""

import ast
import collections
import re
import subprocess
import sys
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
WIRING_PATH = ROOT / "tangent-chromium/patches/apply-wiring.py"
CHROMIUM_SRC = ROOT / "chromium/src"

TABS_API = "chrome/browser/extensions/api/tabs/tabs_api.cc"
API = "tangent::TangentExtensionApi::"

# label -> (stock path, {added call: minimum net additions in that file}).
CONTRACTS = {
    "tab-list gateway install": (
        "chrome/browser/ui/browser_window/internal/browser_window_features.cc",
        {
            "if (tangent::IsTangentLogicalBrowser(browser)) {": 1,
            "std::make_unique<tangent::TangentTabListGateway>(": 1,
        },
    ),
    "stock bridge downcast guard": (
        "chrome/browser/ui/tabs/tab_list_bridge.cc",
        {"tangent::TangentTabListGateway::RefuseForeignInsertion();": 2},
    ),
    "refusal reaches the extension (record)": (
        "extensions/browser/extension_function.cc",
        {
            "&RunningFunctionForEmbedderRefusal(), this);": 1,
            "running->embedder_refusal_ = std::move(error);": 1,
        },
    ),
    # In the one response sink. RespondNow() binds SendResponseImpl directly,
    # so an override in Respond() alone misses every synchronous answer.
    "refusal reaches the extension (respond)": (
        "extensions/browser/extension_function.cc",
        {
            "void ExtensionFunction::SendResponseImpl(bool success) {\n"
            "  DCHECK(!response_callback_.is_null());\n"
            "  DCHECK(!did_respond()) << name_;\n"
            "\n"
            "  // Tangent: an embedder refusal replaces the function's own response.\n"
            "  if (embedder_refusal_) {\n": 1,
        },
    ),
    "tabs.create background insert and presentation": (
        "chrome/browser/extensions/open_tab_helper.cc",
        {
            API + "ShouldRejectTabCreation(": 1,
            "navigate_params.tabstrip_add_types &= ~AddTabTypes::ADD_ACTIVE;": 1,
            API + "PresentCreatedTab(": 1,
        },
    ),
    "developerPrivate.openDevTools activation": (
        "chrome/browser/extensions/api/developer_private/"
        "developer_private_functions.cc",
        {"tab_list->ActivateTab(tab->GetHandle());": 1},
    ),
    "bookmarkManagerPrivate split refusal": (
        "chrome/browser/extensions/api/bookmark_manager_private/"
        "bookmark_manager_private_api.cc",
        {API + "ShouldRejectTabCreation(": 1},
    ),
    "logical active tab (window controller)": (
        "chrome/browser/extensions/browser_extension_window_controller.cc",
        {API + "LogicalActiveContents(logical_id);": 1},
    ),
    "logical active tab (getSelected, captureVisibleTab)": (
        TABS_API,
        {"      window_controller->GetActiveTab();\n"
         "  ::tabs::TabInterface* tab =": 2},
    ),
    "tabGroups logical windowId": (
        "chrome/browser/extensions/extension_tab_util.cc",
        {"    return ExtensionTabUtil::GetWindowId(browser);\n": 1},
    ),
    "tab resolution": (
        "chrome/browser/extensions/extension_tab_util.cc",
        {API + "ResolveTab(": 1, API + "ResolveWindow(": 1,
         API + "ResolveCurrentWindow(": 1},
    ),
    "window resolution": (
        "chrome/browser/extensions/api/tabs/windows_util.cc",
        {API + "ResolveWindow(": 1, API + "ResolveCurrentWindow(": 1},
    ),
    "current-window resolution": (
        "chrome/browser/extensions/chrome_extension_function_details.cc",
        {API + "ResolveCurrentWindow(": 1},
    ),
    "windows.create rejection": (
        TABS_API,
        {API + "ShouldRejectWindowCreate(": 1,
         "tangent_popup, tangent_moves_tab, &tangent_error)) {": 1},
    ),
    "windows.update rejection": (TABS_API, {API + "ShouldRejectWindowUpdate(": 1}),
    "windows.remove rejection": (TABS_API, {API + "ShouldRejectWindowRemove(": 1}),
    "tabs.move destination routing": (TABS_API, {API + "MoveWithinLogicalWindow(": 1}),
    "multi-tab move preflight": (TABS_API, {API + "PreflightLogicalTabMoves(": 1}),
    "hostless-space enumeration": (TABS_API, {API + "CreateAllWindowValues(": 1}),
    "hostless tabs.create materialization": (
        TABS_API, {API + "MaterializeLogicalWindow(": 1}),
    "tabs.update activation": (TABS_API, {API + "ActivateLogicalTab(": 1}),
    "topology preflights": (
        TABS_API,
        {
            API + "ShouldRejectTopologyMutation(": 6,
            "tangent::TabListMutation::kDuplicateTab": 1,
            "tangent::TabListMutation::kPinTab": 1,
            "tangent::TabListMutation::kUnpinTab": 1,
            "tangent::TabListMutation::kHighlightActiveOnly": 1,
            "tangent::TabListMutation::kMoveTab": 1,
            "tangent::TabListMutation::kAddTabsToGroup": 1,
            "tangent::TabListMutation::kUngroup": 1,
        },
    ),
}

# Ways extension code reaches a Browser's tabs other than TabListInterface.
PRIMITIVES = {
    "Navigate": r"(^|[^A-Za-z_:.>])Navigate\(&",
    "GetTabStripModel": r"GetTabStripModel\(",
    "tab_strip_model": r"tab_strip_model\(\)",
    "chrome tab command": (
        r"chrome::(AddTabAt|NewTab|DuplicateTabAt|CloseTab|CloseWebContents"
        r"|SelectNumberedTab|MoveTabsToNewWindow|AddWebContents)\("
    ),
    "TabListBridge downcast": r"static_cast<TabListBridge\*>",
}
INVENTORY_PATHS = [
    "chrome/browser/extensions",
    "chrome/browser/ui/extensions",
    "extensions/browser",
    "chrome/browser/ui/tabs/tab_list_bridge.cc",
]
EXCLUDED = re.compile(r"(^|/)test/|test\.(cc|h|mm)$|_test_|test_util|android")

READ = "read-only"
NEW_WINDOW = "creates or targets a non-Tangent window"
NOT_MAC = "not built on macOS"
OPEN = "OPEN"

# (stock path, primitive) -> (sites, contract label | READ | NEW_WINDOW |
#                             NOT_MAC | OPEN, why).
# OPEN marks a site whose target Browser is chosen by profile (browser_finder
# or browser_navigator), not by the extension: it lands in the last-active
# tabbed Browser, a viewport shell while one exists. That it can never be a
# hidden host is not proven; the checker prints every OPEN site on success.
INVENTORY = {
    ("chrome/browser/extensions/open_tab_helper.cc", "Navigate"): (
        1, "tabs.create background insert and presentation",
        "tabs.create inserts in the background, then presents"),
    (TABS_API, "Navigate"): (
        2, "windows.create rejection",
        "windows.create's navigations target the window it just created"),
    (TABS_API, "chrome tab command"): (
        1, "windows.create rejection",
        "windows.create's empty-window NewTab targets the new window"),
    ("chrome/browser/extensions/api/developer_private/"
     "developer_private_functions.cc", "GetTabStripModel"): (
        1, "developerPrivate.openDevTools activation",
        "the direct ActivateTabAt is replaced by TabListInterface"),
    ("chrome/browser/extensions/api/bookmark_manager_private/"
     "bookmark_manager_private_api.cc", "GetTabStripModel"): (
        1, "bookmarkManagerPrivate split refusal",
        "AddToNewSplit on a Tangent host is refused before the tab opens"),
    ("chrome/browser/extensions/api/bookmark_manager_private/"
     "bookmark_manager_private_api.cc", "Navigate"): (
        1, NEW_WINDOW,
        "openInNewWindow: NEW_WINDOW/OFF_THE_RECORD, then tabs in that window"),
    ("chrome/browser/extensions/api/identity/web_auth_flow.cc",
     "GetTabStripModel"): (
        1, NEW_WINDOW, "launchWebAuthFlow fills the TYPE_POPUP it created"),
    ("chrome/browser/ui/extensions/hosted_app_browser_controller.cc",
     "GetTabStripModel"): (1, READ, "app window's active contents"),
    ("chrome/browser/extensions/api/search/search_api.cc",
     "GetTabStripModel"): (1, READ, "active contents for search.query"),
    ("chrome/browser/extensions/chrome_extensions_browser_client.cc",
     "GetTabStripModel"): (1, READ, "marks tabs reload-required"),
    ("chrome/browser/extensions/extension_tab_util.cc", "GetTabStripModel"): (
        3, READ, "definition, model lookup, SupportsTabGroups query"),
    ("chrome/browser/extensions/extension_tab_util.h", "GetTabStripModel"): (
        1, READ, "declaration"),
    ("chrome/browser/extensions/external_install_error_desktop.cc",
     "GetTabStripModel"): (1, READ, "active contents to anchor a prompt"),
    ("chrome/browser/extensions/theme_installed_infobar_delegate.cc",
     "GetTabStripModel"): (1, READ, "active contents for the undo infobar"),
    ("chrome/browser/extensions/api/terminal/terminal_private_api.cc",
     "chrome tab command"): (1, NOT_MAC, "ChromeOS terminalPrivate (ash)"),
    ("chrome/browser/ui/tabs/tab_list_bridge.cc", "TabListBridge downcast"): (
        2, "stock bridge downcast guard",
        "a Tangent destination is refused before the cast"),
    ("chrome/browser/extensions/api/runtime/chrome_runtime_api_delegate.cc",
     "Navigate"): (1, OPEN, "runtime.setUninstallURL page, by profile"),
    ("chrome/browser/extensions/extension_uninstall_dialog.cc", "Navigate"): (
        1, OPEN, "report-abuse page, by profile"),
    ("chrome/browser/ui/extensions/application_launch.cc",
     "GetTabStripModel"): (
        3, OPEN, "CURRENT_TAB app launch pins/activates in the launch Browser"),
    ("chrome/browser/ui/extensions/application_launch.cc", "Navigate"): (
        2, OPEN, "app launch into the launcher-chosen Browser"),
    ("chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
     "GetTabStripModel"): (2, OPEN, "install UI reads/fills the shown Browser"),
    ("chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
     "chrome tab command"): (1, OPEN, "AddTabAt into an empty shown Browser"),
    ("chrome/browser/ui/extensions/extension_install_ui_desktop.cc",
     "Navigate"): (1, OPEN, "apps page singleton tab, by profile"),
}


def parse_edits(source, path):
    try:
        module = ast.parse(source, filename=str(path))
        node = next(
            node.value
            for node in module.body
            if isinstance(node, ast.Assign)
            and any(
                isinstance(target, ast.Name) and target.id == "EDITS"
                for target in node.targets
            )
        )
        edits = ast.literal_eval(node)
    except (StopIteration, SyntaxError, ValueError) as error:
        raise ValueError(f"cannot parse literal EDITS from {path}: {error}") from error
    return [edit for edit in edits if isinstance(edit, tuple) and len(edit) == 4]


def contract_failures(edits):
    """Contracts whose calls a hunk on their stock path does not add."""
    failures = []
    for label, (path, calls) in CONTRACTS.items():
        for call, minimum in calls.items():
            added = sum(
                replacement.count(call) - anchor.count(call)
                for edit_path, anchor, replacement, _sentinel in edits
                if edit_path == path
            )
            if added < minimum:
                failures.append(
                    f"{label}: {path} adds {added} of {minimum} `{call}`"
                )
    return failures


def stock_sites(chromium_src):
    """(path, primitive) -> sites in the checkout's HEAD (stock) sources."""
    pattern = "|".join(f"({regex})" for regex in PRIMITIVES.values())
    result = subprocess.run(
        ["git", "-C", str(chromium_src), "grep", "-n", "-E", pattern, "HEAD",
         "--", *INVENTORY_PATHS],
        capture_output=True, text=True,
    )
    if result.returncode not in (0, 1):
        raise ValueError(f"git grep failed in {chromium_src}: {result.stderr}")
    lines = []
    for line in result.stdout.splitlines():
        _rev, path, _number, text = line.split(":", 3)
        lines.append((path, text))
    return classify_lines(lines)


def classify_lines(lines):
    sites = collections.Counter()
    for path, text in lines:
        if EXCLUDED.search(path):
            continue
        for name, regex in PRIMITIVES.items():
            if re.search(regex, text):
                sites[(path, name)] += 1
                break
    return sites


def inventory_failures(sites):
    failures = []
    for key in sorted(set(sites) | set(INVENTORY)):
        found = sites.get(key, 0)
        expected = INVENTORY.get(key, (0, None, None))[0]
        if found != expected:
            path, primitive = key
            failures.append(
                f"{path}: {found} `{primitive}` site(s), {expected} classified"
            )
    for key, (_count, disposition, _why) in INVENTORY.items():
        if (disposition not in (READ, NEW_WINDOW, NOT_MAC, OPEN)
                and disposition not in CONTRACTS):
            failures.append(f"{key[0]}: unknown contract `{disposition}`")
    return failures


def run(wiring_path, chromium_src):
    try:
        edits = parse_edits(wiring_path.read_text(), wiring_path)
    except (OSError, ValueError) as error:
        print(f"FAIL: {error}")
        return 1
    if not (chromium_src / "chrome").is_dir():
        print(
            f"FAIL: no Chromium checkout at {chromium_src}; the inventory "
            "half audits its stock sources (pass --chromium-src)"
        )
        return 1
    try:
        sites = stock_sites(chromium_src)
    except ValueError as error:
        print(f"FAIL: {error}")
        return 1

    failures = contract_failures(edits)
    unclassified = inventory_failures(sites)
    if failures:
        print("FAIL: extension contract wiring is incomplete:")
        for failure in failures:
            print(f"  - {failure}")
    if unclassified:
        print(
            "FAIL: stock extension sites that reach a Browser without "
            "TabListInterface changed; classify them in INVENTORY:"
        )
        for failure in unclassified:
            print(f"  - {failure}")
    if failures or unclassified:
        return 1

    open_sites = sorted(key for key, value in INVENTORY.items() if value[1] == OPEN)
    print(
        f"PASS: {len(CONTRACTS)} extension contracts wired; "
        f"{sum(sites.values())} stock host-reaching sites classified "
        f"({len(open_sites)} OPEN, target chosen by profile):"
    )
    for path, primitive in open_sites:
        print(f"  OPEN {path} ({primitive}): {INVENTORY[(path, primitive)][2]}")
    return 0


def self_test():
    real = parse_edits(WIRING_PATH.read_text(), WIRING_PATH)
    if contract_failures(real):
        print(f"FAIL: the tracked wiring fails: {contract_failures(real)}")
        return 1

    # Deleting one interception must turn the checker red, naming it.
    without_install = [
        edit for edit in real
        if "std::make_unique<tangent::TangentTabListGateway>(" not in edit[2]
    ]
    failures = contract_failures(without_install)
    if len(without_install) != len(real) - 1 or not any(
        failure.startswith("tab-list gateway install:") for failure in failures
    ):
        print(f"FAIL: deleting the gateway install was not caught: {failures}")
        return 1

    # A call on the wrong file, or only quoted from its own anchor, or only
    # in a sentinel, is not an interception.
    moved = [
        ("chrome/browser/other.cc", anchor, replacement, sentinel)
        if path == "chrome/browser/ui/tabs/tab_list_bridge.cc"
        else (path, anchor, replacement, sentinel)
        for path, anchor, replacement, sentinel in real
    ]
    requoted = [
        (path, replacement, replacement, sentinel)
        for path, _anchor, replacement, sentinel in real
    ]
    sentinel_only = [
        (path, anchor, anchor, replacement)
        for path, anchor, replacement, _sentinel in real
    ]
    if not any(f.startswith("stock bridge downcast guard:")
               for f in contract_failures(moved)):
        print("FAIL: a guard hunk on the wrong file was accepted")
        return 1
    for name, edits in (("re-quoted", requoted), ("sentinel-only", sentinel_only)):
        if len(contract_failures(edits)) < len(CONTRACTS):
            print(f"FAIL: {name} calls were mistaken for installed hunks")
            return 1

    # The inventory must fail on a new, unclassified site and on a removed one.
    classified = [
        (path, "  Navigate(&params);" if primitive == "Navigate"
         else "  x->GetTabStripModel()" if primitive == "GetTabStripModel"
         else "  chrome::NewTab(b, t);" if primitive == "chrome tab command"
         else "  static_cast<TabListBridge*>(x);")
        for (path, primitive), (count, _d, _w) in INVENTORY.items()
        for _ in range(count)
    ]
    if inventory_failures(classify_lines(classified)):
        print(f"FAIL: the classified inventory fixture fails: "
              f"{inventory_failures(classify_lines(classified))}")
        return 1
    new_site = classified + [
        ("chrome/browser/extensions/api/tabs/tabs_api.cc", "  Navigate(&p);")]
    if not inventory_failures(classify_lines(new_site)):
        print("FAIL: a new unclassified Navigate site was accepted")
        return 1
    if not inventory_failures(classify_lines(classified[1:])):
        print("FAIL: a removed classified site was accepted")
        return 1
    tests_only = classified + [
        ("chrome/browser/extensions/api/tabs/tabs_apitest.cc", "Navigate(&p);"),
        ("extensions/browser/test/foo.cc", "Navigate(&p);"),
    ]
    if inventory_failures(classify_lines(tests_only)):
        print("FAIL: test sources were inventoried")
        return 1

    print(
        "PASS: checker accepts the tracked wiring and rejects a deleted "
        "gateway install, a misplaced guard, re-quoted and sentinel-only "
        "calls, and new or removed stock sites"
    )
    return 0


def main(argv):
    if argv == ["--self-test"]:
        return self_test()
    wiring_path, chromium_src = WIRING_PATH, CHROMIUM_SRC
    args = list(argv)
    while args:
        flag = args.pop(0)
        if flag in ("--wiring", "--chromium-src") and args:
            value = Path(args.pop(0)).resolve()
            if flag == "--wiring":
                wiring_path = value
            else:
                chromium_src = value
        else:
            print(__doc__.split("\n\n")[-1], file=sys.stderr)
            return 2
    return run(wiring_path, chromium_src)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
